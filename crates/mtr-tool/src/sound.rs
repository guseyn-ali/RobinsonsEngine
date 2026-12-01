use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::sound::{write_wav, DbaBank};

use crate::common::collect_ext;

#[derive(Subcommand)]
pub(crate) enum SoundCmd {
    /// List sounds and wave specs in a .dba bank
    List { file: PathBuf },
    /// Scan every .dba bank under a directory
    Scan { dir: PathBuf },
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
    }

    println!(
        "{ok}/{} .dba banks ok, {total_waves} waves, {total_cues} cues, {total_sounds} sounds, {problems} problems",
        files.len()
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
