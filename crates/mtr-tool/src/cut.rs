use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::anim::parse_animations;
use mtr_formats::cut::{
    parse_curves, parse_timeline, CutFile, CutValue, Element, Timeline, KIND_ANIM, KIND_CURVES,
    KIND_TIMELINE,
};

use crate::common::{collect_ext, read_file};

#[derive(Subcommand)]
pub enum CutCmd {
    /// Show a cutscene's parts, tracks, timed elements, curves and animation
    List {
        file: PathBuf,
        /// Also print every curve-link and position/rotation element
        #[arg(long)]
        all: bool,
    },
    /// Parse every .cut under a directory and report problems
    Scan { dir: PathBuf },
}

pub fn run(cmd: CutCmd) -> Result<()> {
    match cmd {
        CutCmd::List { file, all } => list(&file, all),
        CutCmd::Scan { dir } => scan(&dir),
    }
}

fn element_kind_name(kind: i32) -> &'static str {
    match kind {
        3 => "anim",
        5 => "curve",
        6 => "position",
        8 => "rotation",
        9 => "event",
        10 => "kind10",
        11 => "kind11",
        12 => "lens",
        -1 => "cue",
        _ => "?",
    }
}

fn describe(e: &Element) -> String {
    let s = |k| e.get(k).and_then(CutValue::as_str).unwrap_or("");
    let f = |k| e.get(k).map_or(0.0, CutValue::as_f32);
    match e.kind {
        3 => format!("clip {:?}", s(0x10)),
        5 => format!(
            "channel {} <- curve {:?}",
            e.get(0x15).map_or(0, CutValue::as_i32),
            s(0x16)
        ),
        6 => format!("({:.2}, {:.2}, {:.2})", f(0x17), f(0x18), f(0x19)),
        8 => format!(
            "({:.3}, {:.3}, {:.3}, {:.3})",
            f(0x17),
            f(0x18),
            f(0x19),
            f(0x1A)
        ),
        9 if e.get(0x1C).is_some() => format!("sound {:?}", s(0x1C)),
        9 => format!("message {:?} -> {:?}", s(0x2B), s(0x0D)),
        12 => format!("fov {:.1} ({:.3}, {:.3})", f(0x1E), f(0x1F), f(0x20)),
        _ => e
            .fields
            .iter()
            .map(|t| format!("{:#x}={:?}", t.key, t.value))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn list(file: &Path, all: bool) -> Result<()> {
    let bytes = read_file(file)?;
    let cut = CutFile::parse(&bytes)?;
    println!(
        "{}: header {} bytes, {} parts, {} chunks",
        file.display(),
        cut.header_len,
        cut.parts.len(),
        cut.dbl.chunks.len()
    );
    for p in &cut.parts {
        println!("  part {:<48} {:>8} bytes", p.path, p.size);
    }
    if let Some(data) = cut.chunk(KIND_TIMELINE) {
        let tl = Timeline::from_tokens(&parse_timeline(data)?);
        println!(
            "timeline: {:.2} s, {} tracks",
            tl.duration(),
            tl.tracks.len()
        );
        for tr in &tl.tracks {
            let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
            for e in &tr.elements {
                *kinds.entry(element_kind_name(e.kind)).or_default() += 1;
            }
            println!(
                "  track {:<3} {:<20} actor {:<24} model {:<40} {:?}",
                tr.id.as_deref().unwrap_or("-"),
                tr.name,
                tr.instance().unwrap_or("-"),
                tr.model_name().unwrap_or("-"),
                kinds
            );
            for e in &tr.elements {
                let routine = matches!(e.kind, 5 | 6 | 8 | -1);
                if all || !routine {
                    println!(
                        "      {:>7.3} s  {:<8} {}",
                        e.time,
                        element_kind_name(e.kind),
                        describe(e)
                    );
                }
            }
        }
    }
    if let Some(data) = cut.chunk(KIND_CURVES) {
        let curves = parse_curves(data)?;
        let segs: usize = curves.iter().map(|c| c.segments.len()).sum();
        println!("curves: {} ({} Bézier segments)", curves.len(), segs);
        if all {
            for c in &curves {
                println!(
                    "  {:<16} {:>3} seg  {:>6.2} s  start {:>9.3}  mid {:>9.3}  end {:>9.3}",
                    c.name,
                    c.segments.len(),
                    c.duration,
                    c.eval(0.0),
                    c.eval(c.duration * 0.5),
                    c.eval(c.duration)
                );
            }
        }
    }
    if let Some(data) = cut.chunk(KIND_ANIM) {
        let set = parse_animations(data)?;
        for a in &set.anims {
            println!(
                "animation: {} ({} bone tracks of {} bones, end key time {})",
                a.name,
                a.tracks.len(),
                set.bones.len(),
                a.end_time()
            );
        }
    }
    Ok(())
}

#[derive(Default)]
struct Totals {
    files: usize,
    tracks: usize,
    elements: usize,
    curves: usize,
    segments: usize,
    anim_tracks: usize,
    seconds: f32,
    track_types: BTreeMap<String, usize>,
    element_kinds: BTreeMap<i32, usize>,
    anims: usize,
    clips: usize,
    clips_in_cut: usize,
    sounds: BTreeSet<String>,
    messages: BTreeSet<String>,
    time_notes: usize,
}

fn scan_one(bytes: &[u8], t: &mut Totals) -> Result<(), String> {
    let cut = CutFile::parse(bytes).map_err(|e| e.to_string())?;
    let kinds: Vec<u16> = cut.dbl.chunks.iter().map(|c| c.kind).collect();
    if kinds != [KIND_TIMELINE, KIND_CURVES, KIND_ANIM] {
        return Err(format!("chunk kinds {kinds:x?}"));
    }
    if cut.parts.len() != 3 {
        return Err(format!("{} parts in the header", cut.parts.len()));
    }
    let timeline = cut.chunk(KIND_TIMELINE).unwrap();
    let tl = Timeline::from_tokens(&parse_timeline(timeline).map_err(|e| e.to_string())?);
    if tl.declared_tracks() != Some(tl.tracks.len() as i32) {
        return Err(format!(
            "header says {:?} tracks, found {}",
            tl.declared_tracks(),
            tl.tracks.len()
        ));
    }
    if let Some(tr) = tl.tracks.iter().find(|tr| !tr.closed) {
        return Err(format!("track {} has no end marker", tr.name));
    }
    let dur = tl.duration();
    let mut links = BTreeSet::new();
    for tr in &tl.tracks {
        *t.track_types.entry(tr.name.clone()).or_default() += 1;
        let times: Vec<f32> = tr.elements.iter().map(|e| e.time).collect();
        let in_range = times.iter().all(|&x| (0.0..=dur + 1e-3).contains(&x));
        let sorted = times.windows(2).all(|w| w[0] <= w[1] + 1e-6);
        if !(in_range && sorted) {
            t.time_notes += 1;
        }
        for e in &tr.elements {
            *t.element_kinds.entry(e.kind).or_default() += 1;
            if e.kind == 5 {
                if let Some(n) = e.get(0x16).and_then(CutValue::as_str) {
                    links.insert(n.to_owned());
                }
            }
            if let Some(s) = e.get(0x1C).and_then(CutValue::as_str) {
                t.sounds.insert(s.to_owned());
            }
            if let Some(s) = e.get(0x2B).and_then(CutValue::as_str) {
                t.messages.insert(s.to_owned());
            }
        }
        t.elements += tr.elements.len();
    }
    let curves = parse_curves(cut.chunk(KIND_CURVES).unwrap()).map_err(|e| e.to_string())?;
    let names: BTreeSet<String> = curves.iter().map(|c| c.name.clone()).collect();
    if names != links {
        return Err(format!(
            "curve names differ from curve links ({} curves, {} links)",
            names.len(),
            links.len()
        ));
    }
    let set = parse_animations(cut.chunk(KIND_ANIM).unwrap()).map_err(|e| e.to_string())?;
    let anim_names: BTreeSet<&str> = set.anims.iter().map(|a| a.name.as_str()).collect();
    for tr in &tl.tracks {
        for e in tr.elements.iter().filter(|e| e.kind == 3) {
            t.clips += 1;
            if e.get(0x10)
                .and_then(CutValue::as_str)
                .is_some_and(|n| anim_names.contains(n))
            {
                t.clips_in_cut += 1;
            }
        }
    }
    t.files += 1;
    t.anims += set.anims.len();
    t.tracks += tl.tracks.len();
    t.curves += curves.len();
    t.segments += curves.iter().map(|c| c.segments.len()).sum::<usize>();
    t.anim_tracks += set.anims.iter().map(|a| a.tracks.len()).sum::<usize>();
    t.seconds += dur;
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_ext(dir, "cut", &mut files)?;
    files.sort();
    let mut t = Totals::default();
    let mut problems = Vec::new();
    for f in &files {
        let bytes = read_file(f)?;
        if let Err(e) = scan_one(&bytes, &mut t) {
            problems.push(format!(
                "{}: {e}",
                f.strip_prefix(dir).unwrap_or(f).display()
            ));
        }
    }
    println!(
        "{} .cut files, {} parsed: {} tracks, {} elements, {} curves ({} segments), {} animations ({} bone tracks), {:.0} s total, {} problems",
        files.len(),
        t.files,
        t.tracks,
        t.elements,
        t.curves,
        t.segments,
        t.anims,
        t.anim_tracks,
        t.seconds,
        problems.len()
    );
    println!("track types: {:?}", t.track_types);
    println!("element kinds: {:?}", t.element_kinds);
    println!(
        "tracks whose element times leave [0, duration] or go backwards: {}",
        t.time_notes
    );
    println!(
        "anim clips (kind 3): {}, named after an animation in the same .cut: {}",
        t.clips, t.clips_in_cut
    );
    println!("sounds ({}): {:?}", t.sounds.len(), t.sounds);
    println!("messages ({}): {:?}", t.messages.len(), t.messages);
    for p in problems.iter().take(20) {
        println!("PROBLEM {p}");
    }
    Ok(())
}
