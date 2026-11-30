use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use anyhow::Result;
use mtr_formats::dbl::Dbl;
use mtr_formats::texture::{AnimatedTexture, TexFormat, TextureInfo, TextureSet};

use crate::common::{collect_dbls, read_file, write_png, ANIMATED_TEXTURE_CHUNK, TEXTURE_CHUNK};
use crate::TexCmd;

/// A file-system-safe PNG name for a texture.
fn png_name(chunk: usize, t: &TextureInfo) -> String {
    let base = t
        .name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".tga");
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{chunk:02}_{:03}_{clean}.png", t.index)
}

pub fn run(cmd: TexCmd) -> Result<()> {
    match cmd {
        TexCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind == TEXTURE_CHUNK)
            {
                let set = TextureSet::parse(c.data)?;
                println!(
                    "chunk {ci}: {} textures ({})",
                    set.textures.len(),
                    set.source_path
                );
                for t in &set.textures {
                    println!(
                        "  {:>3}  {:<10}  {:>4}x{:<4}  px@{:#08x}  pal@{:#08x} ({:>3})  {}",
                        t.index,
                        format!("{:?}", t.format),
                        t.width,
                        t.height,
                        t.pixel_offset,
                        t.palette_offset,
                        t.palette_len,
                        t.name
                    );
                }
            }
        }
        TexCmd::Export { file, out } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            fs::create_dir_all(&out)?;
            let (mut ok, mut failed) = (0, 0);
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind == TEXTURE_CHUNK)
            {
                let set = TextureSet::parse(c.data)?;
                for t in &set.textures {
                    match set.decode_rgba(t) {
                        Ok(rgba) => {
                            write_png(&out.join(png_name(ci, t)), t.width, t.height, &rgba)?;
                            ok += 1;
                        }
                        // Animated placeholders are exported below, frame by frame.
                        Err(_) if t.is_animated() => {}
                        Err(e) => {
                            eprintln!("skip: {e}");
                            failed += 1;
                        }
                    }
                }
            }
            let mut frames_written = 0;
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind == ANIMATED_TEXTURE_CHUNK)
            {
                let anim = AnimatedTexture::parse(c.data)?;
                let mut seen = BTreeSet::new();
                for (fi, t) in anim.frames.iter().enumerate() {
                    if !seen.insert(t.pixel_offset) {
                        continue;
                    }
                    let name = png_name(ci, t)
                        .replace(".png", &format!("_tex{}_f{fi:03}.png", anim.texture));
                    write_png(&out.join(name), t.width, t.height, &anim.decode_frame(fi)?)?;
                    frames_written += 1;
                }
            }
            println!(
                "wrote {ok} PNGs and {frames_written} animated frames to {} ({failed} skipped)",
                out.display()
            );
        }
        TexCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let mut formats: BTreeMap<u32, (usize, String)> = BTreeMap::new();
            let (mut total, mut decoded, mut sets, mut animated) = (0usize, 0usize, 0usize, 0usize);
            let mut problems = Vec::new();
            let (mut anim_chunks, mut anim_frames, mut anim_images, mut orphans, mut size_mismatch) =
                (0usize, 0usize, 0usize, 0usize, 0usize);
            for f in &files {
                let bytes = read_file(f)?;
                let dbl = Dbl::parse(&bytes)?;
                // Animated chunks, checked against the file's placeholders.
                let placeholders: Vec<_> = dbl
                    .chunks
                    .iter()
                    .filter(|c| c.kind == TEXTURE_CHUNK)
                    .filter_map(|c| TextureSet::parse(c.data).ok())
                    .flat_map(|s| s.textures.into_iter().filter(|t| t.is_animated()))
                    .collect();
                let mut covered = BTreeSet::new();
                for c in dbl
                    .chunks
                    .iter()
                    .filter(|c| c.kind == ANIMATED_TEXTURE_CHUNK)
                {
                    anim_chunks += 1;
                    let a = match AnimatedTexture::parse(c.data) {
                        Ok(a) => a,
                        Err(e) => {
                            problems.push(format!("{}: animated: {e}", f.display()));
                            continue;
                        }
                    };
                    match placeholders.iter().find(|t| t.index as u32 == a.texture) {
                        Some(ph) => {
                            covered.insert(a.texture);
                            if a.frames
                                .iter()
                                .any(|fr| (fr.width, fr.height) != (ph.width, ph.height))
                            {
                                size_mismatch += 1;
                            }
                        }
                        None => problems.push(format!(
                            "{}: animated chunk names texture {} which is not a placeholder",
                            f.display(),
                            a.texture
                        )),
                    }
                    anim_images += a.unique_images();
                    for i in 0..a.frames.len() {
                        match a.decode_frame(i) {
                            Ok(_) => anim_frames += 1,
                            Err(e) => {
                                problems.push(format!("{}: animated frame {i}: {e}", f.display()))
                            }
                        }
                    }
                }
                orphans += placeholders
                    .iter()
                    .filter(|t| !covered.contains(&(t.index as u32)))
                    .count();
                for c in dbl.chunks.iter().filter(|c| c.kind == TEXTURE_CHUNK) {
                    sets += 1;
                    let set = match TextureSet::parse(c.data) {
                        Ok(s) => s,
                        Err(e) => {
                            problems.push(format!("{}: {e}", f.display()));
                            continue;
                        }
                    };
                    for t in &set.textures {
                        total += 1;
                        let entry = formats.entry(t.raw_format).or_insert((0, String::new()));
                        entry.0 += 1;
                        if entry.1.is_empty() {
                            let rel = f.strip_prefix(&dir).unwrap_or(f).display();
                            entry.1 =
                                format!("{rel} #{} {}x{} {}", t.index, t.width, t.height, t.name);
                        }
                        if t.is_animated() {
                            animated += 1;
                            continue;
                        }
                        if matches!(t.format, TexFormat::Unknown(_)) {
                            continue;
                        }
                        match set.decode_rgba(t) {
                            Ok(_) => decoded += 1,
                            Err(e) => problems.push(format!("{}: {e}", f.display())),
                        }
                    }
                }
            }
            println!(
                "{sets} texture sets, {total} textures, {decoded} decoded, {animated} animated placeholders, {} problems",
                problems.len()
            );
            println!(
                "animated chunks: {anim_chunks}, {anim_frames} frames ({anim_images} distinct images) decoded; \
                 placeholders without a chunk: {orphans}; frame size != placeholder size: {size_mismatch}"
            );
            println!("\nformat   count  example");
            for (fmt, (n, ex)) in &formats {
                println!("{fmt:#06x}  {n:>6}  [{:?}] {ex}", TexFormat::from_raw(*fmt));
            }
            for p in problems.iter().take(20) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}
