use std::collections::BTreeMap;

use anyhow::{Context, Result};
use mtr_formats::anim::{parse_action_names, parse_animations, AnimSet, Animation, Channel};
use mtr_formats::dbl::Dbl;

use crate::common::{collect_ext, read_file};
use crate::AnimCmd;

const ANIM_CHUNK: u16 = 0x100;
const ACTION_NAMES_CHUNK: u16 = 0x102;

pub fn load_anim_set(bytes: &[u8]) -> Result<AnimSet> {
    let dbl = Dbl::parse(bytes)?;
    let c = dbl
        .chunks
        .iter()
        .find(|c| c.kind == ANIM_CHUNK)
        .context("no 0x100 animation chunk")?;
    Ok(parse_animations(c.data)?)
}

pub fn run(cmd: AnimCmd) -> Result<()> {
    let key_count = |a: &Animation| -> usize {
        a.tracks
            .iter()
            .flat_map(|t| t.channels.iter())
            .map(|c| if let Channel::Keys(k) = c { k.len() } else { 0 })
            .sum()
    };
    match cmd {
        AnimCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            let set = load_anim_set(&bytes)?;
            println!("{} bones, {} animations", set.bones.len(), set.anims.len());
            for (i, a) in set.anims.iter().enumerate() {
                let props: Vec<String> = a
                    .properties
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                println!(
                    "  {i:>3}  {:<16} frames {:>4}  end {:>5}  tracks {:>3}  keys {:>6}  {}",
                    a.name,
                    a.duration,
                    a.end_time(),
                    a.tracks.len(),
                    key_count(a),
                    props.join(" ")
                );
            }
            if let Some(c) = dbl.chunks.iter().find(|c| c.kind == ACTION_NAMES_CHUNK) {
                let names = parse_action_names(c.data)?;
                println!(
                    "actions: {}",
                    names
                        .iter()
                        .map(|(id, n)| format!("{n}={id}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
        }
        AnimCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_ext(&dir, "mdb", &mut files)?;
            files.sort();
            let (mut anims, mut tracks, mut keys, mut actions) = (0usize, 0usize, 0usize, 0usize);
            let mut masks: BTreeMap<u32, usize> = BTreeMap::new();
            let mut problems = Vec::new();
            for f in &files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                let result = (|| -> Result<()> {
                    let set = load_anim_set(&bytes)?;
                    anims += set.anims.len();
                    for a in &set.anims {
                        tracks += a.tracks.len();
                        keys += key_count(a);
                        for t in &a.tracks {
                            *masks.entry(t.mask).or_default() += 1;
                        }
                    }
                    let dbl = Dbl::parse(&bytes)?;
                    if let Some(c) = dbl.chunks.iter().find(|c| c.kind == ACTION_NAMES_CHUNK) {
                        actions += parse_action_names(c.data)?.len();
                    }
                    Ok(())
                })();
                if let Err(e) = result {
                    problems.push(format!("{rel}: {e:#}"));
                }
            }
            println!(
                "{} .mdb files, {anims} animations, {tracks} tracks, {keys} keys, {actions} action names, {} problems",
                files.len(),
                problems.len()
            );
            let mut top: Vec<_> = masks.into_iter().collect();
            top.sort_by(|a, b| b.1.cmp(&a.1));
            println!(
                "most common track masks: {}",
                top.iter()
                    .take(8)
                    .map(|(m, n)| format!("{m:#05x}:{n}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            for p in problems.iter().take(15) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}
