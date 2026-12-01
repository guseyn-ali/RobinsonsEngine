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
    /// Deep check of curves, channels, rotations, models, and keyframes across all .cut files
    Check { dir: PathBuf },
}

pub fn run(cmd: CutCmd) -> Result<()> {
    match cmd {
        CutCmd::List { file, all } => list(&file, all),
        CutCmd::Scan { dir } => scan(&dir),
        CutCmd::Check { dir } => check(&dir),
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

fn check(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_ext(dir, "cut", &mut files)?;
    files.sort();

    // (track_type, channel) -> count
    let mut chan_counts: BTreeMap<(String, i32), usize> = BTreeMap::new();
    // channel -> (matched, total, max_err)
    let mut pos_match = [0usize; 3];
    let mut pos_total = [0usize; 3];
    let mut pos_max_err = [0.0f32; 3];

    // Rotation comparison by track type: (track_type, channel) -> (matched, total, max_err)
    let mut rot_match: BTreeMap<(String, i32), (usize, usize, f32)> = BTreeMap::new();
    let mut lens_match = (0usize, 0usize, 0.0f32); // channel 12 vs 0x1E
    let mut ch8_10_samples: Vec<(String, i32, f32, f32, f32)> = Vec::new();
    let mut cam_ch7_files: Vec<(String, [f32; 4])> = Vec::new();
    let mut pos_mismatches: Vec<(String, i32, f32, f32, f32)> = Vec::new();

    // Kind-8 stats by track_type: (count, min_norm, max_norm, min_w, max_w, max_abs_xyz)
    let mut rot8_stats: BTreeMap<String, (usize, f32, f32, f32, f32, f32)> = BTreeMap::new();
    let mut cam_rot_samples: Vec<(String, [f32; 4])> = Vec::new();
    let mut actor_rot_samples: Vec<(String, [f32; 4])> = Vec::new();

    // K3: index all .DBL models under data_dx/{characters,avatars,objects} by lowercase path/stem
    // The game root is the nearest folder above `dir` that holds `data_dx` (so `data/` and
    // `data/cutscene/` both work); without it model lookups would silently all miss.
    let data_dx = dir
        .ancestors()
        .map(|a| a.join("data_dx"))
        .find(|d| d.is_dir())
        .ok_or_else(|| anyhow::anyhow!("no data_dx folder above {}", dir.display()))?;
    let mut dbl_index: BTreeMap<String, PathBuf> = BTreeMap::new();
    for sub in ["characters", "avatars", "objects"] {
        let mut sub_files = Vec::new();
        let _ = collect_ext(&data_dx.join(sub), "DBL", &mut sub_files);
        for p in sub_files {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                dbl_index.insert(stem.to_ascii_lowercase(), p.clone());
            }
            if let Ok(rel) = p.strip_prefix(&data_dx) {
                let rel_s = rel
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                dbl_index.insert(rel_s.trim_end_matches(".dbl").to_owned(), p);
            }
        }
    }
    let mut skel_cache: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
    let mut load_skel = |model: &str| -> Option<BTreeSet<String>> {
        let key = model
            .replace('\\', "/")
            .to_ascii_lowercase()
            .trim_end_matches(".dbl")
            .trim_end_matches(".mdb")
            .to_owned();
        if let Some(cached) = skel_cache.get(&key) {
            return cached.clone();
        }
        let stem = key.rsplit('/').next().unwrap_or(&key);
        let path = dbl_index.get(&key).or_else(|| dbl_index.get(stem));
        let mut found = None;
        if let Some(p) = path {
            if let Ok(b) = read_file(p) {
                if let Ok(dbl) = mtr_formats::dbl::Dbl::parse(&b) {
                    for c in &dbl.chunks {
                        if c.kind == 0x23 {
                            if let Ok(Some(bones)) = mtr_formats::skeleton::parse_skeleton(c.data) {
                                found = Some(
                                    bones
                                        .into_iter()
                                        .map(|bn| mtr_formats::anim::bone_key(&bn.name))
                                        .collect::<BTreeSet<_>>(),
                                );
                                break;
                            }
                        }
                    }
                }
            }
        }
        skel_cache.insert(key, found.clone());
        found
    };

    let mut actor_rows: Vec<String> = Vec::new();
    let mut k14_vals: BTreeMap<i32, usize> = BTreeMap::new();
    let mut k1d_vals: BTreeMap<String, usize> = BTreeMap::new();
    let mut k21_vals: BTreeMap<String, usize> = BTreeMap::new();
    let mut k3c_vals: BTreeMap<String, usize> = BTreeMap::new();
    let mut k10_11_counts: BTreeMap<(String, i32), usize> = BTreeMap::new();
    let mut missing_models: BTreeSet<String> = BTreeSet::new();
    let mut cam_ok = 0usize;
    let mut cam_total = 0usize;
    let mut min_fov = f32::INFINITY;
    let mut max_fov = f32::NEG_INFINITY;
    let mut bone_pcts: Vec<f32> = Vec::new();

    for f in &files {
        let fname = f
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_owned();
        let bytes = read_file(f)?;
        let cut = CutFile::parse(&bytes)?;
        let tl = Timeline::from_tokens(&parse_timeline(cut.chunk(KIND_TIMELINE).unwrap())?);
        let curves = parse_curves(cut.chunk(KIND_CURVES).unwrap())?;
        let anims = parse_animations(cut.chunk(KIND_ANIM).unwrap())?;
        let curve_map: BTreeMap<&str, _> = curves.iter().map(|c| (c.name.as_str(), c)).collect();

        for tr in &tl.tracks {
            if tr.name == "Camera" {
                cam_total += 1;
                let mut finite = true;
                for ch in 1..=7 {
                    if let Some(c) = tr
                        .elements
                        .iter()
                        .find(|e| e.kind == 5 && e.get(0x15).map(CutValue::as_i32) == Some(ch))
                        .and_then(|e| e.get(0x16).and_then(CutValue::as_str))
                        .and_then(|n| curve_map.get(n))
                    {
                        for t in [0.0, c.duration * 0.5, c.duration] {
                            if !c.eval(t).is_finite() {
                                finite = false;
                            }
                        }
                    }
                }
                if let Some(fov_c) = tr
                    .elements
                    .iter()
                    .find(|e| e.kind == 5 && e.get(0x15).map(CutValue::as_i32) == Some(12))
                    .and_then(|e| e.get(0x16).and_then(CutValue::as_str))
                    .and_then(|n| curve_map.get(n))
                {
                    for t in [0.0, fov_c.duration * 0.5, fov_c.duration] {
                        let fv = fov_c.eval(t);
                        if !fv.is_finite() {
                            finite = false;
                        } else {
                            min_fov = min_fov.min(fv);
                            max_fov = max_fov.max(fv);
                        }
                    }
                } else if let Some(l) = tr.elements.iter().find(|e| e.kind == 12) {
                    if let Some(fv) = l.get(0x1E).map(CutValue::as_f32) {
                        min_fov = min_fov.min(fv);
                        max_fov = max_fov.max(fv);
                    }
                }
                if finite {
                    cam_ok += 1;
                }
            }
            if let Some(v) = tr.get(0x14) {
                *k14_vals.entry(v.as_i32()).or_default() += 1;
            }
            if tr.name == "MainCharacter" || tr.name == "EnvironmentalActor" {
                let inst = tr.instance().unwrap_or("-");
                let model = tr.model_name().unwrap_or("");
                let lookup = if !model.is_empty() {
                    model
                } else if tr.name == "MainCharacter" {
                    "wilbur_low"
                } else {
                    match inst.to_ascii_lowercase().as_str() {
                        "uncle_art" | "art" => "uncleart_low",
                        "unclelazlo" => "lazlo_hi",
                        "unclegaston" => "unclegaston_low",
                        "auntbilly" => "auntbilly_hi",
                        "frog_frankie" => "frankie_hi",
                        "franny" => "franny_hi",
                        "stanley" => "stanley_adult_hi",
                        _ => inst,
                    }
                };
                let skel = load_skel(lookup);
                if skel.is_none() && !model.is_empty() {
                    missing_models.insert(model.to_owned());
                }
                let clips: Vec<&str> = tr
                    .elements
                    .iter()
                    .filter(|e| e.kind == 3)
                    .filter_map(|e| e.get(0x10).and_then(CutValue::as_str))
                    .collect();
                let mut match_str = String::from("-");
                if let (Some(sk), Some(clip_name)) = (&skel, clips.first()) {
                    if let Some(anim) = anims.anims.iter().find(|a| a.name == *clip_name) {
                        let anim_bones: BTreeSet<&str> = anim
                            .tracks
                            .iter()
                            .filter_map(|t| anims.bones.get(t.bone).map(|s| s.name.as_str()))
                            .collect();
                        // Matched the way the viewer poses them (`anim::bone_key`).
                        let hits = anim_bones
                            .iter()
                            .filter(|b| sk.contains(&mtr_formats::anim::bone_key(b)))
                            .count();
                        // How many of the clip's animated bones the model's skeleton has: the
                        // number that says whether the clip can drive this model. (Clips animate
                        // only part of a rig, so hits / skeleton size is low by design.)
                        let pct = if anim_bones.is_empty() {
                            0.0
                        } else {
                            hits as f32 * 100.0 / anim_bones.len() as f32
                        };
                        bone_pcts.push(pct);
                        match_str = format!(
                            "{hits}/{} clip bones ({pct:.0}%), skeleton has {}",
                            anim_bones.len(),
                            sk.len()
                        );
                    }
                }
                actor_rows.push(format!(
                    "  {fname:<20} {:<18} inst={:<20} model={:<22} skel={:<6} clip={:?} bones={match_str}",
                    tr.name,
                    inst,
                    if model.is_empty() { "-" } else { model },
                    if skel.is_some() { "ok" } else { "MISS" },
                    clips.first().copied().unwrap_or("-"),
                ));
            }
            for e in &tr.elements {
                if let Some(v) = e.get(0x1D) {
                    *k1d_vals.entry(format!("{v:?}")).or_default() += 1;
                }
                if let Some(v) = e.get(0x21) {
                    *k21_vals.entry(format!("{v:?}")).or_default() += 1;
                }
                if let Some(v) = e.get(0x3C) {
                    *k3c_vals.entry(format!("{v:?}")).or_default() += 1;
                }
                if e.kind == 10 || e.kind == 11 {
                    *k10_11_counts.entry((tr.name.clone(), e.kind)).or_default() += 1;
                }
            }
            let pos = tr.elements.iter().find(|e| e.kind == 6);
            let rot = tr.elements.iter().find(|e| e.kind == 8);
            let lens = tr.elements.iter().find(|e| e.kind == 12);

            if let Some(r) = rot {
                let v = [
                    r.get(0x17).map_or(0.0, CutValue::as_f32),
                    r.get(0x18).map_or(0.0, CutValue::as_f32),
                    r.get(0x19).map_or(0.0, CutValue::as_f32),
                    r.get(0x1A).map_or(0.0, CutValue::as_f32),
                ];
                let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2] + v[3] * v[3]).sqrt();
                let st = rot8_stats.entry(tr.name.clone()).or_insert((
                    0,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    0.0,
                ));
                st.0 += 1;
                st.1 = st.1.min(norm);
                st.2 = st.2.max(norm);
                st.3 = st.3.min(v[3]);
                st.4 = st.4.max(v[3]);
                st.5 = st.5.max(v[0].abs().max(v[1].abs()).max(v[2].abs()));
                if tr.name == "Camera" && cam_rot_samples.len() < 8 {
                    cam_rot_samples.push((fname.clone(), v));
                } else if tr.name != "Camera" && actor_rot_samples.len() < 8 {
                    actor_rot_samples.push((format!("{fname}:{}", tr.name), v));
                }
            }

            for e in tr.elements.iter().filter(|e| e.kind == 5) {
                let ch = e.get(0x15).map_or(-1, CutValue::as_i32);
                *chan_counts.entry((tr.name.clone(), ch)).or_default() += 1;
                let cname = e.get(0x16).and_then(CutValue::as_str).unwrap_or("");
                let Some(curve) = curve_map.get(cname) else {
                    continue;
                };
                let v0 = curve.eval(0.0);
                match ch {
                    1..=3 => {
                        let idx = (ch - 1) as usize;
                        if let Some(p) = pos {
                            let key = [0x17, 0x18, 0x19][idx];
                            let ev = p.get(key).map_or(0.0, CutValue::as_f32);
                            let err = (v0 - ev).abs();
                            pos_total[idx] += 1;
                            if err < 1e-2 {
                                pos_match[idx] += 1;
                            } else {
                                pos_mismatches.push((
                                    format!("{fname}:{}", tr.name),
                                    ch,
                                    e.time,
                                    v0,
                                    ev,
                                ));
                            }
                            pos_max_err[idx] = pos_max_err[idx].max(err);
                        }
                    }
                    4..=7 => {
                        if let Some(r) = rot {
                            let key = [0x17, 0x18, 0x19, 0x1A][(ch - 4) as usize];
                            let ev = r.get(key).map_or(0.0, CutValue::as_f32);
                            let err = (v0 - ev).abs();
                            let entry = rot_match
                                .entry((tr.name.clone(), ch))
                                .or_insert((0, 0, 0.0));
                            entry.1 += 1;
                            if err < 1e-2 {
                                entry.0 += 1;
                            }
                            entry.2 = entry.2.max(err);
                            if tr.name == "Camera" && ch == 7 {
                                let v = [
                                    r.get(0x17).map_or(0.0, CutValue::as_f32),
                                    r.get(0x18).map_or(0.0, CutValue::as_f32),
                                    r.get(0x19).map_or(0.0, CutValue::as_f32),
                                    r.get(0x1A).map_or(0.0, CutValue::as_f32),
                                ];
                                cam_ch7_files.push((fname.clone(), v));
                            }
                        }
                    }
                    8..=10 => {
                        if ch8_10_samples.len() < 12 {
                            ch8_10_samples.push((
                                format!("{fname}:{}", tr.name),
                                ch,
                                v0,
                                curve.eval(curve.duration * 0.5),
                                curve.eval(curve.duration),
                            ));
                        }
                    }
                    12 => {
                        if let Some(l) = lens {
                            let ev = l.get(0x1E).map_or(0.0, CutValue::as_f32);
                            let err = (v0 - ev).abs();
                            lens_match.1 += 1;
                            if err < 1e-2 {
                                lens_match.0 += 1;
                            }
                            lens_match.2 = lens_match.2.max(err);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    println!("=== Curve channels by track type ===");
    for ((tt, ch), cnt) in &chan_counts {
        println!("  {tt:<20} ch {ch:>2}: {cnt}");
    }
    println!("=== Position (ch 1..3 vs kind-6 0x17..0x19 at t=0) ===");
    for i in 0..3 {
        println!(
            "  ch {}: {}/{} matched (<0.01), max_err = {:.6}",
            i + 1,
            pos_match[i],
            pos_total[i],
            pos_max_err[i]
        );
    }
    println!("=== Rotation (ch 4..7 vs kind-8 0x17..0x1A at t=0) ===");
    for ((tt, ch), (m, tot, max_e)) in &rot_match {
        println!("  {tt:<20} ch {ch}: {m}/{tot} matched (<0.01), max_err = {max_e:.6}");
    }
    println!(
        "=== Lens (ch 12 vs kind-12 0x1E at t=0): {}/{} matched (<0.01), max_err = {:.6} ===",
        lens_match.0, lens_match.1, lens_match.2
    );
    println!("=== Position mismatches ===");
    for m in &pos_mismatches {
        println!("  {:?}", m);
    }
    println!("=== Camera tracks with ch 7 ===");
    for (f, v) in &cam_ch7_files {
        println!("  {f:<20} {:?}", v);
    }
    println!("=== Sample ch 8..10 ===");
    for s in &ch8_10_samples {
        println!(
            "  {:<32} ch {}: start={:.3} mid={:.3} end={:.3}",
            s.0, s.1, s.2, s.3, s.4
        );
    }
    println!("=== Kind-8 stats by track type ===");
    for (tt, (cnt, min_n, max_n, min_w, max_w, max_xyz)) in &rot8_stats {
        println!(
            "  {tt:<20} n={cnt:>3}  norm=[{min_n:.3}, {max_n:.3}]  w=[{min_w:.3}, {max_w:.3}]  max|xyz|={max_xyz:.3}"
        );
    }
    println!("=== Sample Camera kind-8 ===");
    for (f, v) in &cam_rot_samples {
        println!("  {f:<20} {:?}", v);
    }
    println!("=== Sample Actor kind-8 ===");
    for (f, v) in &actor_rot_samples {
        println!("  {f:<32} {:?}", v);
    }
    println!("=== Character tracks ({}) ===", actor_rows.len());
    for r in actor_rows.iter().take(30) {
        println!("{r}");
    }
    if actor_rows.len() > 30 {
        println!("  ... ({} more)", actor_rows.len() - 30);
    }
    println!(
        "=== Missing explicit model_name ({}): {:?} ===",
        missing_models.len(),
        missing_models
    );
    println!("=== Open keys ===");
    println!("  0x14 (track): {:?}", k14_vals);
    println!("  0x1D (kind 3): {:?}", k1d_vals);
    println!("  0x21 (kind 12): {:?}", k21_vals);
    println!("  0x3C (kind 3): {:?}", k3c_vals);
    println!("  kind 10/11 by track type: {:?}", k10_11_counts);
    let min_b = bone_pcts.iter().copied().fold(f32::INFINITY, f32::min);
    let max_b = bone_pcts.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let avg_b = if bone_pcts.is_empty() {
        0.0
    } else {
        bone_pcts.iter().sum::<f32>() / bone_pcts.len() as f32
    };
    println!(
        "=== Bulk summary: cameras {cam_ok}/{cam_total} finite (FOV [{min_fov:.1}, {max_fov:.1}]), clip bones found in the model's skeleton {min_b:.0}%..{max_b:.0}% (avg {avg_b:.1}%, n={}) ===",
        bone_pcts.len()
    );
    Ok(())
}
