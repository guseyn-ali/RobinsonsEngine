//! `mtr font`: bitmap fonts (`data_dx/fonts/*.fnt` + atlas `.DBL`, buttons in `CtrlBtns.DBL`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::Subcommand;
use mtr_formats::dbl::Dbl;
use mtr_formats::font::{fallback, Font, GlyphRef, FIRST_CHAR};
use mtr_formats::lang::{parse_chars, Dct, Localisation};
use mtr_formats::texture::TextureSet;

use crate::common::{collect_ext, read_file, write_png, TEXTURE_CHUNK};

#[derive(Subcommand)]
pub enum FontCmd {
    /// Show a font's header, glyphs, specials and properties
    List { file: PathBuf },
    /// Render text with a font to a PNG (atlas .DBL next to the .fnt; buttons from CtrlBtns.DBL)
    Render {
        file: PathBuf,
        /// Text to draw; `\n` starts a new line, `\xNN` a control/button code
        #[arg(long, default_value = "")]
        text: String,
        /// Draw the text of these string IDs instead (needs --game)
        #[arg(long)]
        id: Vec<String>,
        /// Game install, for --id
        #[arg(long)]
        game: Option<PathBuf>,
        /// Draw the atlas cell outlines (debug)
        #[arg(long)]
        boxes: bool,
        /// Light background instead of dark blue
        #[arg(long)]
        light: bool,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Parse every .fnt under a directory, check it against its atlas and report problems
    Scan { dir: PathBuf },
}

pub fn run(cmd: FontCmd) -> Result<()> {
    match cmd {
        FontCmd::List { file } => list(&file),
        FontCmd::Render {
            file,
            text,
            id,
            game,
            boxes,
            light,
            out,
        } => render(&file, &text, &id, game.as_deref(), boxes, light, &out),
        FontCmd::Scan { dir } => scan(&dir),
    }
}

fn load_font(path: &Path) -> Result<Font> {
    Font::parse(&read_file(path)?).with_context(|| format!("parsing {}", path.display()))
}

/// One decoded texture: width, height, RGBA.
type Image = (u32, u32, Vec<u8>);

/// Every texture of a .DBL, decoded.
fn load_textures(path: &Path) -> Result<Vec<Image>> {
    let bytes = read_file(path)?;
    let dbl = Dbl::parse(&bytes)?;
    let mut out = Vec::new();
    for c in dbl.chunks.iter().filter(|c| c.kind == TEXTURE_CHUNK) {
        let set = TextureSet::parse(c.data)?;
        for t in &set.textures {
            out.push((t.width, t.height, set.decode_rgba(t)?));
        }
    }
    Ok(out)
}

/// `foo.fnt` → `foo.DBL` (any case).
fn atlas_path(fnt: &Path) -> Option<PathBuf> {
    let stem = fnt.file_stem()?.to_string_lossy().to_string();
    let dir = fnt.parent()?;
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dbl"))
                && p.file_stem()
                    .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(&stem))
        })
}

fn buttons_path(fnt: &Path, font: &Font) -> Option<PathBuf> {
    // strings[0] is "fonts/CtrlBtns.DBL", relative to data_dx/.
    let rel = font.strings.first()?;
    let name = Path::new(rel).file_name()?;
    let p = fnt.parent()?.join(name);
    p.exists().then_some(p)
}

fn list(file: &Path) -> Result<()> {
    let f = load_font(file)?;
    println!("version {}, metrics {:?}", f.version, f.metrics);
    for (i, s) in f.strings.iter().enumerate() {
        println!("string {i}: {s:?}");
    }
    println!("block ({}): {:08x?}", f.block.len(), f.block);
    println!(
        "map: {} entries (U+{:04X}..U+{:04X})",
        f.map.len(),
        FIRST_CHAR,
        FIRST_CHAR + f.map.len() as u32 - 1
    );
    for (i, v) in f.map.iter().enumerate() {
        let ch = char::from_u32(FIRST_CHAR + i as u32).unwrap_or('?');
        if *v != 0 {
            let shown = if (ch as u32) < 0x20 {
                format!("\\x{:02x}", ch as u32)
            } else {
                ch.to_string()
            };
            print!("{shown}={v} ");
        }
    }
    println!();
    for (i, g) in f.glyphs.iter().enumerate() {
        println!(
            "glyph {i:>3}: rect {:?} ({}x{})  a {:.3} top {:.3} b {:.3} c {:.3} adv {:.3} lh {:.1} unk {:?}",
            g.rect,
            g.width(),
            g.height(),
            g.a,
            g.top,
            g.b,
            g.c,
            g.advance(),
            g.line_height,
            g.unk
        );
    }
    for (i, s) in f.specials.iter().enumerate() {
        println!(
            "special {i:>2}: char 0x{:02x} -> button texture {} scale {}",
            s.ch, s.texture, s.scale
        );
    }
    for p in &f.properties {
        println!("property {:>2}: {:?}", p.id, p.values);
    }
    Ok(())
}

/// Expand `\n` and `\xNN` escapes typed on the command line.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('x') => {
                let hex: String = it.by_ref().take(2).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

fn ids_text(game: &Path, ids: &[String]) -> Result<String> {
    let dir = game.join("data").join("lang");
    let id_dct = Dct::parse(&read_file(&dir.join("StringIDs_WIN32.dct"))?)?;
    let text = Dct::parse(&read_file(&dir.join("ENGLISH_WIN32.dct"))?)?;
    let loc = Localisation::new(&id_dct, text);
    let lines: Vec<String> = ids
        .iter()
        .map(|id| {
            loc.get(id)
                .map(str::to_string)
                .unwrap_or_else(|| format!("<{id}?>"))
        })
        .collect();
    Ok(lines.join("\n"))
}

/// Alpha-blend `src` (RGBA, `sw` wide) rectangle onto `dst` at (`dx`, `dy`), scaled by `scale`.
#[allow(clippy::too_many_arguments)]
fn blit(
    dst: &mut [u8],
    dw: i32,
    dh: i32,
    src: &[u8],
    sw: u32,
    rect: [i32; 4],
    dx: i32,
    dy: i32,
    scale: f32,
) {
    let (rw, rh) = (rect[2] - rect[0], rect[3] - rect[1]);
    let (ow, oh) = ((rw as f32 * scale) as i32, (rh as f32 * scale) as i32);
    for y in 0..oh {
        for x in 0..ow {
            let (tx, ty) = (dx + x, dy + y);
            if tx < 0 || ty < 0 || tx >= dw || ty >= dh {
                continue;
            }
            let sx = rect[0] + (x as f32 / scale) as i32;
            let sy = rect[1] + (y as f32 / scale) as i32;
            let si = ((sy as u32 * sw + sx as u32) * 4) as usize;
            let Some(s) = src.get(si..si + 4) else {
                continue;
            };
            let a = s[3] as u32;
            let di = ((ty * dw + tx) * 4) as usize;
            for k in 0..3 {
                let d = dst[di + k] as u32;
                dst[di + k] = ((s[k] as u32 * a + d * (255 - a)) / 255) as u8;
            }
        }
    }
}

fn render(
    file: &Path,
    text: &str,
    ids: &[String],
    game: Option<&Path>,
    boxes: bool,
    light: bool,
    out: &Path,
) -> Result<()> {
    let font = load_font(file)?;
    let atlas_file = atlas_path(file).context("no atlas .DBL next to the .fnt")?;
    let atlas = load_textures(&atlas_file)?;
    let Some((aw, _, apx)) = atlas.first() else {
        bail!("{} has no texture", atlas_file.display());
    };
    let buttons = match buttons_path(file, &font) {
        Some(p) => load_textures(&p)?,
        None => Vec::new(),
    };
    let text = if ids.is_empty() {
        unescape(text)
    } else {
        let game = game.context("--id needs --game")?;
        ids_text(game, ids)?
    };
    let mut expanded = String::new();
    for ch in text.chars() {
        match fallback(ch) {
            Some(s) if font.lookup(ch) == GlyphRef::Missing => expanded.push_str(s),
            _ => expanded.push(ch),
        }
    }

    let lh = font.line_height();
    let pad = 8i32;
    // Lay out once to size the image.
    let lines: Vec<&str> = expanded.split('\n').collect();
    let width_of = |line: &str| -> f32 {
        line.chars()
            .map(|ch| match font.lookup(ch) {
                GlyphRef::Glyph(g) => g.advance(),
                GlyphRef::Special(s) => buttons
                    .get(s.texture as usize)
                    .map_or(0.0, |b| b.0 as f32 * s.scale),
                GlyphRef::Missing => 0.0,
            })
            .sum()
    };
    let w = lines.iter().map(|l| width_of(l)).fold(0.0, f32::max).ceil() as i32 + 2 * pad;
    let h = (lh * lines.len() as f32).ceil() as i32 + 2 * pad;
    let (w, h) = (w.max(1), h.max(1));
    let mut img = vec![0u8; (w * h * 4) as usize];
    for px in img.as_chunks_mut::<4>().0 {
        px.copy_from_slice(if light {
            &[235, 225, 200, 255]
        } else {
            &[40, 60, 110, 255]
        });
    }
    let mut missing = BTreeSet::new();
    for (li, line) in lines.iter().enumerate() {
        let top = pad as f32 + lh * li as f32;
        let mut pen = pad as f32;
        for ch in line.chars() {
            match font.lookup(ch) {
                GlyphRef::Glyph(g) => {
                    // Centre the padded cell on the ink box [pen + a, pen + a + b].
                    let x = pen + g.a - (g.width() as f32 - g.b) / 2.0;
                    let y = top + g.top;
                    blit(
                        &mut img,
                        w,
                        h,
                        apx,
                        *aw,
                        g.rect,
                        x.round() as i32,
                        y.round() as i32,
                        1.0,
                    );
                    if boxes {
                        let (x0, y0) = (x.round() as i32, y.round() as i32);
                        for (bx, by) in (0..g.width())
                            .flat_map(|i| [(x0 + i, y0), (x0 + i, y0 + g.height() - 1)])
                            .chain(
                                (0..g.height())
                                    .flat_map(|j| [(x0, y0 + j), (x0 + g.width() - 1, y0 + j)]),
                            )
                        {
                            if bx >= 0 && by >= 0 && bx < w && by < h {
                                let i = ((by * w + bx) * 4) as usize;
                                img[i..i + 3].copy_from_slice(&[255, 0, 0]);
                            }
                        }
                    }
                    pen += g.advance();
                }
                GlyphRef::Special(s) => {
                    if let Some((bw, bh, bpx)) = buttons.get(s.texture as usize) {
                        let bw_s = *bw as f32 * s.scale;
                        // Buttons sit centred on the line.
                        let y = top + (lh - *bh as f32 * s.scale) / 2.0;
                        let rect = [0, 0, *bw as i32, *bh as i32];
                        blit(
                            &mut img, w, h, bpx, *bw, rect, pen as i32, y as i32, s.scale,
                        );
                        pen += bw_s;
                    }
                }
                GlyphRef::Missing => {
                    missing.insert(ch);
                }
            }
        }
    }
    write_png(out, w as u32, h as u32, &img)?;
    println!("wrote {} ({w}x{h})", out.display());
    if !missing.is_empty() {
        println!("no glyph for: {:?}", missing.iter().collect::<String>());
    }
    Ok(())
}

fn scan(dir: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_ext(dir, "fnt", &mut files)?;
    files.sort();
    if files.is_empty() {
        bail!("no .fnt files under {}", dir.display());
    }
    let root = dir.to_path_buf();
    let mut problems: Vec<String> = Vec::new();
    let (mut glyphs, mut specials, mut mapped, mut props) = (0usize, 0usize, 0usize, 0usize);
    let mut prop_ids: BTreeMap<u16, usize> = BTreeMap::new();
    let mut faces: BTreeSet<String> = BTreeSet::new();
    let mut covered = Vec::new();
    for file in &files {
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(file)
            .display()
            .to_string();
        let bytes = read_file(file)?;
        let f = match Font::parse(&bytes) {
            Ok(f) => f,
            Err(e) => {
                problems.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let mut p = |s: String| problems.push(format!("{rel}: {s}"));
        let size = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        if size != bytes.len() {
            p(format!("size field {size} != file length {}", bytes.len()));
        }
        if bytes[0x0c..0x10] != bytes[0x3c..0x40] {
            p("0x0C != property offset".into());
        }
        if !(6..=7).contains(&f.strings.len()) || f.strings[0] != "fonts/CtrlBtns.DBL" {
            p(format!("unexpected strings {:?}", f.strings));
        }
        faces.insert(f.strings[1..f.strings.len().min(4)].join(", "));
        glyphs += f.glyphs.len();
        specials += f.specials.len();
        props += f.properties.len();
        for pr in &f.properties {
            *prop_ids.entry(pr.id).or_default() += 1;
        }

        // Atlas: one texture; every glyph rectangle inside it; props 7/8 = its size.
        let atlas = atlas_path(file).map(|a| load_textures(&a));
        let (aw, ah) = match atlas {
            Some(Ok(t)) if t.len() == 1 => (t[0].0 as i32, t[0].1 as i32),
            Some(Ok(t)) => {
                p(format!("atlas has {} textures", t.len()));
                continue;
            }
            Some(Err(e)) => {
                p(format!("atlas: {e:#}"));
                continue;
            }
            None => {
                p("no atlas .DBL".into());
                continue;
            }
        };
        if f.property(7) != Some(aw as u32) || f.property(8) != Some(ah as u32) {
            p(format!(
                "properties 7/8 {:?}/{:?} != atlas {aw}x{ah}",
                f.property(7),
                f.property(8)
            ));
        }
        for (i, g) in f.glyphs.iter().enumerate() {
            let [x0, y0, x1, y1] = g.rect;
            if x0 < 0 || y0 < 0 || x1 > aw || y1 > ah || x1 < x0 || y1 < y0 {
                p(format!("glyph {i} rect {:?} outside {aw}x{ah}", g.rect));
            }
            if g.line_height != f.metrics[0] {
                p(format!(
                    "glyph {i} line height {} != {}",
                    g.line_height, f.metrics[0]
                ));
            }
            if g.unk != [0, 0] {
                p(format!("glyph {i} unknown words {:?}", g.unk));
            }
        }

        // Map: every value in range, every glyph used at least once, specials consistent.
        let mut used = vec![false; f.glyphs.len()];
        for (i, &v) in f.map.iter().enumerate() {
            if v > 0 {
                mapped += 1;
                match used.get_mut(v as usize - 1) {
                    Some(u) => *u = true,
                    None => p(format!("map {i} -> glyph {} out of range", v - 1)),
                }
            } else if v < 0 && (-(v as i32) - 1) as usize >= f.specials.len() {
                p(format!(
                    "map {i} -> special {} out of range",
                    -(v as i32) - 1
                ));
            }
        }
        if let Some(i) = used.iter().position(|u| !u) {
            p(format!("glyph {i} not used by the map"));
        }
        let mut from_props = Vec::new();
        for pr in f.properties.iter().filter(|pr| pr.id == 19) {
            if let [code_idx, _, _] = pr.values[..] {
                from_props.push((code_idx & 0xffff, code_idx >> 16));
            }
        }
        for (k, s) in f.specials.iter().enumerate() {
            let want = -(k as i32 + 1);
            let at = s.ch.checked_sub(FIRST_CHAR).map(|i| i as usize);
            if at.and_then(|i| f.map.get(i)).map(|&v| v as i32) != Some(want) {
                p(format!("special {k} (char 0x{:02x}) not mapped back", s.ch));
            }
            if s.texture >= 18 {
                p(format!("special {k} texture {} >= 18 buttons", s.texture));
            }
            if from_props.get(k) != Some(&(s.ch, s.texture)) {
                p(format!("special {k} differs from property 19"));
            }
        }

        // Language coverage against the matching `.chars` list, where the install has one.
        let lang = file
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .and_then(|s| s.rsplit('_').next().map(str::to_ascii_uppercase))
            .unwrap_or_default();
        let game = dir
            .ancestors()
            .find(|a| a.join("data").join("lang").is_dir());
        if let Some(game) = game {
            let chars = game
                .join("data")
                .join("lang")
                .join(format!("{lang}_WIN32_all.chars"));
            if let Ok(b) = read_file(&chars) {
                match parse_chars(&b) {
                    Ok(list) => {
                        let (mut ok, mut fb) = (0usize, Vec::new());
                        for ch in &list {
                            if f.lookup(*ch) != GlyphRef::Missing {
                                ok += 1;
                            } else if fallback(*ch).is_some_and(|s| {
                                s.chars().all(|c| f.lookup(c) != GlyphRef::Missing)
                            }) {
                                fb.push(*ch);
                            } else {
                                p(format!("no glyph or fallback for {ch:?}"));
                            }
                        }
                        covered.push(format!(
                            "{rel}: {ok}/{} {lang} chars have glyphs, {} by fallback {:?}",
                            list.len(),
                            fb.len(),
                            fb.iter().collect::<String>()
                        ));
                    }
                    Err(e) => p(format!("{}: {e}", chars.display())),
                }
            }
        }
    }
    println!(
        "font scan: {} .fnt files, {glyphs} glyphs, {mapped} mapped chars, {specials} button specials, {props} properties, {} problems",
        files.len(),
        problems.len()
    );
    println!("  faces: {faces:?}");
    println!("  property ids (count): {prop_ids:?}");
    for c in &covered {
        println!("  {c}");
    }
    println!("  problems: {}", problems.len());
    for p in problems.iter().take(20) {
        println!("    {p}");
    }
    Ok(())
}
