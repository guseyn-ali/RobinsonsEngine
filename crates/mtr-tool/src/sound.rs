use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::dbl::Dbl;
use mtr_formats::sound::{parse_emitters_chunk, parse_sound_zones_chunk, write_wav, DbaBank};

use crate::common::{collect_dbls, collect_ext};

#[derive(Subcommand)]
pub(crate) enum SoundCmd {
    /// List sounds and wave specs in a .dba bank
    List { file: PathBuf },
    /// Scan every .dba bank under a directory
    Scan { dir: PathBuf },
    /// Scan every 0x600 (emitters) and 0x601 (zones) chunk in .dbl files under a directory
    Emitters { dir: PathBuf },
    /// Export a named sound from a .dba bank to a WAV file
    Export {
        file: PathBuf,
        name: String,
        out: PathBuf,
    },
}

pub(crate) fn run(cmd: SoundCmd) -> Result<()> {
    match cmd {
        SoundCmd::List { file } => list(&file),
        SoundCmd::Scan { dir } => scan(&dir),
        SoundCmd::Emitters { dir } => scan_emitters(&dir),
        SoundCmd::Export { file, name, out } => export(&file, &name, &out),
    }
}

fn list(file: &Path) -> Result<()> {
    let data = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let bank = DbaBank::parse(&data).with_context(|| format!("parsing {}", file.display()))?;
    println!(
        "{}: {} waves, {} cues, {} sounds (ver={:#x})",
        file.display(),
        bank.waves.len(),
        bank.cues.len(),
        bank.sounds.len(),
        bank.version
    );
    for snd in &bank.sounds {
        let wave_info = snd
            .cue_indices
            .first()
            .and_then(|&ci| bank.cues.get(ci))
            .and_then(|c| bank.waves.get(c.wave_index))
            .map(|w| {
                format!(
                    "{}Hz {}ch {}bit {:.2}s{}",
                    w.sample_rate,
                    w.channels,
                    w.bits_per_sample,
                    w.duration_secs(),
                    if w.looping { " [loop]" } else { "" }
                )
            })
            .unwrap_or_else(|| "no wave".to_string());
        println!(
            "  {:<36} cues={} ({})",
            snd.name,
            snd.cue_indices.len(),
            wave_info
        );
    }
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_ext(dir, "dba", &mut files)?;
    files.sort();
    let mut ok = 0usize;
    let mut total_waves = 0usize;
    let mut total_cues = 0usize;
    let mut total_sounds = 0usize;
    let mut ptr_total = 0usize;
    let mut ptr_str = 0usize;
    let mut ptr_tbl = 0usize;
    let mut problems = 0usize;

    for path in &files {
        let data = match fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                println!("ERROR {}: {e}", path.display());
                problems += 1;
                continue;
            }
        };
        let bank = match DbaBank::parse(&data) {
            Ok(b) => b,
            Err(e) => {
                println!("ERROR {}: {e}", path.display());
                problems += 1;
                continue;
            }
        };
        for wi in 0..bank.waves.len() {
            if let Err(e) = bank.decode_wave_pcm(&data, wi) {
                println!("ERROR {} wave {wi}: {e}", path.display());
                problems += 1;
            }
        }
        ok += 1;
        total_waves += bank.waves.len();
        total_cues += bank.cues.len();
        total_sounds += bank.sounds.len();
        ptr_total += bank.pointer_stats.total;
        ptr_str += bank.pointer_stats.exact_string_starts;
        ptr_tbl += bank.pointer_stats.exact_table_entries;
    }

    println!(
        "{ok}/{} .dba banks ok, {total_waves} waves, {total_cues} cues, {total_sounds} sounds, {problems} problems ({}/{} self-relative ptrs exact: {ptr_str} strings, {ptr_tbl} table entries)",
        files.len(),
        ptr_str + ptr_tbl,
        ptr_total
    );
    if problems > 0 {
        anyhow::bail!("{problems} problems found");
    }
    Ok(())
}

fn scan_emitters(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_dbls(dir, &mut files)?;
    files.sort();
    let mut em_chunks = 0usize;
    let mut zn_chunks = 0usize;
    let mut total_emitters = 0usize;
    let mut total_zones = 0usize;
    let mut problems = 0usize;

    for path in &files {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                println!("ERROR {}: {e}", path.display());
                problems += 1;
                continue;
            }
        };
        let dbl = match Dbl::parse(&bytes) {
            Ok(d) => d,
            Err(_) => continue,
        };
        for (idx, ch) in dbl.chunks.iter().enumerate() {
            if ch.kind == 0x0600 {
                em_chunks += 1;
                match parse_emitters_chunk(ch.trimmed()) {
                    Ok(ems) => total_emitters += ems.len(),
                    Err(e) => {
                        println!("ERROR {} chunk {idx} (0x0600): {e}", path.display());
                        problems += 1;
                    }
                }
            } else if ch.kind == 0x0601 {
                zn_chunks += 1;
                match parse_sound_zones_chunk(ch.trimmed()) {
                    Ok(zns) => total_zones += zns.len(),
                    Err(e) => {
                        println!("ERROR {} chunk {idx} (0x0601): {e}", path.display());
                        problems += 1;
                    }
                }
            }
        }
    }

    println!(
        "{em_chunks} 0x600 chunks ({total_emitters} emitters), {zn_chunks} 0x601 chunks ({total_zones} zones), {problems} problems"
    );
    if problems > 0 {
        anyhow::bail!("{problems} problems found");
    }
    Ok(())
}

fn export(file: &Path, name: &str, out: &Path) -> Result<()> {
    let data = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let bank = DbaBank::parse(&data).with_context(|| format!("parsing {}", file.display()))?;
    let (wave, samples) = bank
        .decode_sound_pcm(&data, name)
        .with_context(|| format!("decoding {name}"))?;
    let wav = write_wav(&samples, wave.sample_rate, wave.channels);
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(out, wav).with_context(|| format!("writing {}", out.display()))?;
    let peak = samples.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0);
    println!(
        "exported {name} -> {} ({}Hz, {}ch, {:.3}s, {} samples, peak={peak})",
        out.display(),
        wave.sample_rate,
        wave.channels,
        wave.duration_secs(),
        samples.len()
    );
    Ok(())
}
