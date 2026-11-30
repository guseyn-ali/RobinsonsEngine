mod light;
mod render;

use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use mtr_formats::hog::Hog;

#[derive(Parser)]
#[command(name = "mtr", about = "Inspect Meet the Robinsons game data")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Work with .hog archives
    Hog {
        #[command(subcommand)]
        cmd: HogCmd,
    },
    /// Work with .dbl chunk bundles
    Dbl {
        #[command(subcommand)]
        cmd: DblCmd,
    },
    /// Work with textures (dbl chunk 0x82)
    Tex {
        #[command(subcommand)]
        cmd: TexCmd,
    },
    /// Work with meshes (dbl chunks 0x22 static, 0x23 skinned)
    Mesh {
        #[command(subcommand)]
        cmd: MeshCmd,
    },
    /// Work with materials (dbl chunks 0x67, 0x29)
    Mat {
        #[command(subcommand)]
        cmd: MatCmd,
    },
    /// Work with skeletons (bone records after the models in dbl chunk 0x23)
    Skel {
        #[command(subcommand)]
        cmd: SkelCmd,
    },
    /// Work with animations (.mdb files, chunks 0x100 and 0x102)
    Anim {
        #[command(subcommand)]
        cmd: AnimCmd,
    },
    /// Work with level layout (scene nodes, dbl chunk 0x60)
    World {
        #[command(subcommand)]
        cmd: WorldCmd,
    },
    /// Work with lights (0x200) and locators (0x201)
    Light {
        #[command(subcommand)]
        cmd: light::LightCmd,
    },
}

#[derive(Subcommand)]
enum WorldCmd {
    /// List a level's scene nodes with the model each one places
    List { file: PathBuf },
    /// Check every level's nodes against its models
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum AnimCmd {
    /// List the animations and action names in an .mdb
    List { file: PathBuf },
    /// Parse every .mdb under a directory and report problems
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum SkelCmd {
    /// Print a file's bone tree with bind-pose positions
    List { file: PathBuf },
    /// Parse every skeleton under a directory and report problems
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum MatCmd {
    /// List materials in a .dbl with the textures they use
    List { file: PathBuf },
    /// Cross-check materials against textures and meshes in every .dbl under a directory
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum MeshCmd {
    /// List the models in a .dbl
    List { file: PathBuf },
    /// Export models to one Wavefront OBJ (each part as its own group)
    Obj {
        file: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Export only models whose name contains this text
        #[arg(long)]
        filter: Option<String>,
        /// Include every part, not just part 0 (extra parts look like LODs)
        #[arg(long)]
        all_parts: bool,
    },
    /// Render models to a shaded PNG (orthographic, software rasteriser)
    Png {
        file: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Render only models whose name contains this text
        #[arg(long)]
        filter: Option<String>,
        /// Include every part, not just part 0 (extra parts look like LODs)
        #[arg(long)]
        all_parts: bool,
        /// Camera: iso, top, front, side
        #[arg(long, default_value = "iso")]
        view: String,
        #[arg(long, default_value_t = 768)]
        size: u32,
        /// Ignore materials and draw flat grey
        #[arg(long)]
        flat: bool,
        /// Frame to show for animated textures
        #[arg(long, default_value_t = 0)]
        frame: usize,
        /// Draw the skeleton (bind pose) on top
        #[arg(long)]
        bones: bool,
        /// Pose the model with an animation from this .mdb (skins the mesh; add --bones for the skeleton)
        #[arg(long)]
        anim: Option<PathBuf>,
        /// Animation name (case-insensitive substring) for --anim
        #[arg(long, default_value = "")]
        clip: String,
        /// Key time to sample for --anim
        #[arg(long, default_value_t = 0.0)]
        time: f32,
        /// With --anim, render the whole clip as an animated PNG
        #[arg(long)]
        animate: bool,
        /// Playback rate for --animate (frames per second)
        #[arg(long, default_value_t = 30)]
        fps: u16,
    },
    /// Parse every mesh chunk under a directory and report problems
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum TexCmd {
    /// List textures in a .dbl
    List { file: PathBuf },
    /// Decode textures in a .dbl to PNG files
    Export {
        file: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
    },
    /// Check every texture under a directory: formats, sizes, bounds
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum DblCmd {
    /// List the chunks in a bundle
    List { file: PathBuf },
    /// Write each chunk's data to <out>/<index>_<kind>.bin
    Extract {
        file: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
    },
    /// Parse every .dbl under a directory and summarise chunk types
    Scan { dir: PathBuf },
}

#[derive(Subcommand)]
enum HogCmd {
    /// List the files in an archive
    List { archive: PathBuf },
    /// Extract every file (or only the named ones) into a directory
    Extract {
        archive: PathBuf,
        #[arg(short, long, default_value = "extracted")]
        out: PathBuf,
        /// Only extract these entry names (case-insensitive)
        names: Vec<String>,
    },
}

fn open_hog(path: &Path) -> Result<Hog<BufReader<File>>> {
    let f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    Hog::open(BufReader::new(f)).with_context(|| format!("parsing {}", path.display()))
}

/// Turns an archive entry name into a relative path that cannot escape `out`.
fn safe_relative(name: &str) -> Result<PathBuf> {
    let p = PathBuf::from(name.replace('\\', "/"));
    if p.components().any(|c| !matches!(c, Component::Normal(_))) {
        bail!("refusing unsafe entry name {name:?}");
    }
    Ok(p)
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Hog {
            cmd: HogCmd::List { archive },
        } => {
            let hog = open_hog(&archive)?;
            let h = &hog.header;
            println!(
                "{}: {} files, alignment {:#x}, hashes {:08x}/{:08x}",
                archive.display(),
                hog.entries.len(),
                h.alignment,
                h.hash_0c,
                h.hash_18
            );
            for e in &hog.entries {
                println!(
                    "{:>10}  {:#010x}  {:08x}  {}",
                    e.size, e.offset, e.hash, e.name
                );
            }
        }
        Cmd::Hog {
            cmd:
                HogCmd::Extract {
                    archive,
                    out,
                    names,
                },
        } => {
            let mut hog = open_hog(&archive)?;
            let wanted: Vec<_> = hog
                .entries
                .iter()
                .filter(|e| {
                    names.is_empty() || names.iter().any(|n| n.eq_ignore_ascii_case(&e.name))
                })
                .cloned()
                .collect();
            if wanted.is_empty() {
                bail!("no matching entries");
            }
            for e in &wanted {
                let dest = out.join(safe_relative(&e.name)?);
                if let Some(dir) = dest.parent() {
                    fs::create_dir_all(dir)?;
                }
                fs::write(&dest, hog.read(e)?)
                    .with_context(|| format!("writing {}", dest.display()))?;
            }
            println!("extracted {} files to {}", wanted.len(), out.display());
        }
        Cmd::Dbl { cmd } => dbl_cmd(cmd)?,
        Cmd::Tex { cmd } => tex_cmd(cmd)?,
        Cmd::Mesh { cmd } => mesh_cmd(cmd)?,
        Cmd::Mat { cmd } => mat_cmd(cmd)?,
        Cmd::Skel { cmd } => skel_cmd(cmd)?,
        Cmd::Anim { cmd } => anim_cmd(cmd)?,
        Cmd::World { cmd } => world_cmd(cmd)?,
        Cmd::Light { cmd } => light::run(cmd)?,
    }
    Ok(())
}

/// Static (0x22) and skinned (0x23) mesh chunks.
fn is_mesh_chunk(kind: u16) -> bool {
    matches!(kind, 0x22 | 0x23)
}

fn mesh_cmd(cmd: MeshCmd) -> Result<()> {
    use mtr_formats::dbl::Dbl;
    use mtr_formats::mesh::parse_models;
    use std::collections::BTreeMap;
    use std::io::Write;

    match cmd {
        MeshCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| is_mesh_chunk(c.kind))
            {
                let models = parse_models(c.data).with_context(|| format!("chunk {ci}"))?;
                println!("chunk {ci}: {} models", models.len());
                for (i, m) in models.iter().enumerate() {
                    let Some(p) = m.parts.first() else {
                        println!("  {i:>4}  (no parts)  {}", m.name);
                        continue;
                    };
                    let verts: usize = p.vbufs.iter().map(|v| v.vertices.len()).sum();
                    let tris: usize = p.draws.iter().map(|d| d.triangles(&p.indices).len()).sum();
                    let fvfs: Vec<_> = p.vbufs.iter().map(|v| format!("{:#x}", v.fvf)).collect();
                    println!(
                        "  {i:>4}  parts {}  vbufs {}  draws {:>3}  verts {verts:>6}  tris {tris:>6}  fvf {}  {}",
                        m.parts.len(),
                        p.vbufs.len(),
                        p.draws.len(),
                        fvfs.join(","),
                        m.name
                    );
                }
            }
        }
        MeshCmd::Obj {
            file,
            out,
            filter,
            all_parts,
        } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            let mut w = std::io::BufWriter::new(
                File::create(&out).with_context(|| format!("creating {}", out.display()))?,
            );
            writeln!(
                w,
                "# exported by mtr from {}",
                file.file_name().unwrap_or_default().to_string_lossy()
            )?;
            let (mut base, mut n_models, mut n_tris) = (1usize, 0usize, 0usize);
            for c in dbl.chunks.iter().filter(|c| is_mesh_chunk(c.kind)) {
                for m in parse_models(c.data)? {
                    if filter
                        .as_ref()
                        .is_some_and(|f| !m.name.contains(f.as_str()))
                    {
                        continue;
                    }
                    n_models += 1;
                    let obj_name = m.name.replace(char::is_whitespace, "_");
                    writeln!(w, "o {obj_name}")?;
                    let take = if all_parts { m.parts.len() } else { 1 };
                    for (pi, part) in m.parts.iter().take(take).enumerate() {
                        writeln!(w, "g {obj_name}_part{pi}")?;
                        for vb in &part.vbufs {
                            for v in &vb.vertices {
                                writeln!(
                                    w,
                                    "v {} {} {}",
                                    v.position[0], v.position[1], v.position[2]
                                )?;
                                let uv = v.uv.unwrap_or([0.0, 0.0]);
                                // D3D V runs down; OBJ V runs up.
                                writeln!(w, "vt {} {}", uv[0], 1.0 - uv[1])?;
                                let n = v.normal.unwrap_or([0.0, 0.0, 0.0]);
                                writeln!(w, "vn {} {} {}", n[0], n[1], n[2])?;
                            }
                        }
                        let mut vb_base = Vec::new();
                        let mut acc = base;
                        for vb in &part.vbufs {
                            vb_base.push(acc);
                            acc += vb.vertices.len();
                        }
                        for d in &part.draws {
                            let b = vb_base[d.vbuf as usize];
                            for t in d.triangles(&part.indices) {
                                let [a, b2, c2] = t.map(|i| i as usize + b);
                                writeln!(w, "f {a}/{a}/{a} {b2}/{b2}/{b2} {c2}/{c2}/{c2}")?;
                                n_tris += 1;
                            }
                        }
                        base = acc;
                    }
                }
            }
            w.flush()?;
            println!(
                "wrote {n_models} models, {} vertices, {n_tris} triangles to {}",
                base - 1,
                out.display()
            );
        }
        MeshCmd::Png {
            file,
            out,
            filter,
            all_parts,
            view,
            size,
            flat,
            frame,
            bones,
            anim,
            clip,
            time,
            animate,
            fps,
        } => {
            let bytes = read_file(&file)?;
            let scene = load_scene(&bytes)?;
            let mut images: Vec<render::Image> = Vec::new();
            let mut image_of_texture: BTreeMap<u16, Option<usize>> = BTreeMap::new();
            let mut tris = Vec::new();
            // Per triangle corner: the skeleton bone it is skinned to, if any.
            let mut tri_bones: Vec<[Option<usize>; 3]> = Vec::new();
            // Untextured draws: (material has no layers, texture failed to decode).
            let (mut no_layers, mut undecodable) = (0usize, 0usize);
            for m in scene.meshes.iter().flatten() {
                if filter
                    .as_ref()
                    .is_some_and(|f| !m.name.contains(f.as_str()))
                {
                    continue;
                }
                let take = if all_parts { m.parts.len() } else { 1 };
                for part in m.parts.iter().take(take) {
                    for d in &part.draws {
                        let vb = &part.vbufs[d.vbuf as usize];
                        // draw -> group -> material -> base texture -> decoded image
                        let texture = part
                            .groups
                            .get(d.group as usize)
                            .and_then(|g| scene.materials.get(g.material as usize))
                            .and_then(|mat| mat.base_texture());
                        let image = match (flat, texture) {
                            (false, Some(t)) => *image_of_texture.entry(t).or_insert_with(|| {
                                let (width, height, rgba) = scene.texture_rgba(t, frame)?;
                                images.push(render::Image {
                                    width,
                                    height,
                                    rgba,
                                });
                                Some(images.len() - 1)
                            }),
                            _ => None,
                        };
                        if !flat && image.is_none() {
                            if texture.is_none() {
                                no_layers += 1;
                            } else {
                                undecodable += 1;
                            }
                        }
                        for t in d.triangles(&part.indices) {
                            let v = t.map(|i| &vb.vertices[i as usize]);
                            tris.push(render::Tri {
                                pos: v.map(|v| v.position),
                                uv: v.map(|v| v.uv.unwrap_or([0.0, 0.0])),
                                image,
                            });
                            tri_bones.push(v.map(|v| part.vertex_bone(d, v)));
                        }
                    }
                }
            }
            let view = render::View::parse(&view)?;
            let untextured = format!(
                "untextured draws: {no_layers} empty material, {undecodable} undecodable texture"
            );
            let Some(mdb) = &anim else {
                // Static render, optionally with the bind-pose skeleton.
                let mut lines = Vec::new();
                if bones {
                    for skel in &scene.skeletons {
                        for (i, b) in skel.iter().enumerate().skip(1) {
                            if b.parent as usize != i {
                                lines.push([skel[b.parent as usize].position(), b.position()]);
                            }
                        }
                    }
                }
                if tris.is_empty() && lines.is_empty() {
                    bail!("no triangles matched");
                }
                let rgba = render::render(&tris, &images, &lines, size, view, None);
                write_png(&out, size, size, &rgba)?;
                println!(
                    "rendered {} triangles with {} textures to {} ({untextured})",
                    tris.len(),
                    images.len(),
                    out.display()
                );
                return Ok(());
            };

            let skel = scene
                .skeletons
                .first()
                .context("this file has no skeleton to pose")?;
            let mdb_bytes = read_file(mdb)?;
            let set = load_anim_set(&mdb_bytes)?;
            let a = set
                .anims
                .iter()
                .find(|a| a.name.to_lowercase().contains(&clip.to_lowercase()))
                .with_context(|| format!("no animation matching {clip:?}"))?;

            // Poses the model at one key time: rigid skinning, one bone per vertex,
            // position × inverse_bind[bone] × posed_world[bone].
            let pose_at = |time: f32| -> (Vec<render::Tri>, Vec<[[f32; 3]; 2]>, usize, usize) {
                let posed = mtr_formats::anim::pose(skel, &set, a, time);
                let skin: Vec<_> = (0..skel.len())
                    .map(|b| mtr_formats::anim::mat4_mul(&skel[b].inverse_bind, &posed.world[b]))
                    .collect();
                let mut out_tris = tris.clone();
                let mut unskinned = 0usize;
                for (tri, tb) in out_tris.iter_mut().zip(&tri_bones) {
                    for (p, b) in tri.pos.iter_mut().zip(tb) {
                        match b.and_then(|b| skin.get(b)) {
                            Some(m) => {
                                let v = [p[0], p[1], p[2], 1.0];
                                *p = [0, 1, 2].map(|j| (0..4).map(|k| v[k] * m[k][j]).sum());
                            }
                            None => unskinned += 1,
                        }
                    }
                }
                let mut lines = Vec::new();
                if bones {
                    let pos = posed.positions();
                    for (i, b) in skel.iter().enumerate().skip(1) {
                        if b.parent as usize != i {
                            lines.push([pos[b.parent as usize], pos[i]]);
                        }
                    }
                }
                (out_tris, lines, posed.matched, unskinned)
            };

            if !animate {
                let (ptris, lines, matched, unskinned) = pose_at(time);
                println!(
                    "posing {:?} at t={time} ({matched} of {} bones animated)",
                    a.name,
                    skel.len()
                );
                if unskinned > 0 {
                    println!("{unskinned} triangle corners had no bone and stay in bind pose");
                }
                let rgba = render::render(&ptris, &images, &lines, size, view, None);
                write_png(&out, size, size, &rgba)?;
                println!(
                    "rendered {} triangles with {} textures to {} ({untextured})",
                    ptris.len(),
                    images.len(),
                    out.display()
                );
                return Ok(());
            }

            // Whole clip: one frame per 10 key-time units (one 30 fps frame), shared framing.
            let end = a.end_time().max(10) as usize;
            let frames: Vec<_> = (0..=end).step_by(10).map(|t| pose_at(t as f32)).collect();
            let fit = frames
                .iter()
                .map(|(ft, fl, _, _)| render::bounds(ft, fl, view))
                .reduce(render::union)
                .context("clip has no frames")?;
            let file = File::create(&out).with_context(|| format!("creating {}", out.display()))?;
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), size, size);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_animated(frames.len() as u32, 0)?;
            enc.set_frame_delay(1, fps)?;
            let mut writer = enc.write_header()?;
            for (ft, fl, _, _) in &frames {
                writer.write_image_data(&render::render(ft, &images, fl, size, view, Some(fit)))?;
            }
            writer.finish()?;
            println!(
                "rendered {:?}: {} frames at {fps} fps to {} ({untextured})",
                a.name,
                frames.len(),
                out.display()
            );
        }
        MeshCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            #[derive(Default)]
            struct KindStats {
                chunks: usize,
                models: usize,
                empty: usize,
                empty_example: Option<String>,
                tris: usize,
                parts: BTreeMap<usize, usize>,
                layouts: BTreeMap<String, usize>,
            }
            let mut kinds: BTreeMap<u16, KindStats> = BTreeMap::new();
            let mut fvfs: BTreeMap<u32, usize> = BTreeMap::new();
            let mut prims: BTreeMap<u32, usize> = BTreeMap::new();
            let mut problems = Vec::new();
            for f in &files {
                let bytes = read_file(f)?;
                let dbl = Dbl::parse(&bytes)?;
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                for c in dbl.chunks.iter().filter(|c| is_mesh_chunk(c.kind)) {
                    let k = kinds.entry(c.kind).or_default();
                    k.chunks += 1;
                    match parse_models(c.data) {
                        Ok(ms) => {
                            for (mi, m) in ms.iter().enumerate() {
                                k.models += 1;
                                *k.parts.entry(m.parts.len()).or_default() += 1;
                                let Some(p0) = m.parts.first() else {
                                    k.empty += 1;
                                    k.empty_example.get_or_insert_with(|| {
                                        format!("{rel} model {mi} {:?}", m.name)
                                    });
                                    continue;
                                };
                                for p in &m.parts {
                                    for vb in &p.vbufs {
                                        *fvfs.entry(vb.fvf).or_default() += 1;
                                        let l = &vb.layout;
                                        let desc: String = [
                                            ("B", l.blend),
                                            ("N", l.normal),
                                            ("C", l.color),
                                            ("T", l.uv),
                                            ("T2", l.uv2),
                                        ]
                                        .iter()
                                        .filter(|(_, o)| o.is_some())
                                        .map(|(s, _)| *s)
                                        .collect::<Vec<_>>()
                                        .join("+");
                                        *k.layouts
                                            .entry(format!(
                                                "P{}{desc}",
                                                if desc.is_empty() { "" } else { "+" }
                                            ))
                                            .or_default() += 1;
                                    }
                                    for d in &p.draws {
                                        *prims.entry(d.prim_type).or_default() += 1;
                                    }
                                }
                                k.tris += p0
                                    .draws
                                    .iter()
                                    .map(|d| d.triangles(&p0.indices).len())
                                    .sum::<usize>();
                            }
                        }
                        Err(e) => problems.push(format!("{rel} chunk {:#x}: {e}", c.kind)),
                    }
                }
            }
            println!("{} mesh chunks failed", problems.len());
            for (kind, k) in &kinds {
                println!(
                    "\nkind {kind:#06x}: {} chunks, {} models ({} with no parts), {} part-0 triangles",
                    k.chunks, k.models, k.empty, k.tris
                );
                println!("  parts per model: {:?}", k.parts);
                println!(
                    "  vertex layouts (P=pos B=blend N=normal C=colour T=uv): {}",
                    k.layouts
                        .iter()
                        .map(|(l, n)| format!("{l}:{n}"))
                        .collect::<Vec<_>>()
                        .join("  ")
                );
                if let Some(e) = &k.empty_example {
                    println!("  e.g. empty: {e}");
                }
            }
            println!(
                "\nvertex formats (FVF -> vbufs, 0 = declaration only): {}",
                fvfs.iter()
                    .map(|(k, v)| format!("{k:#x}:{v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            println!("primitive types: {prims:?}");
            for p in problems.iter().take(20) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}

const TEXTURE_CHUNK: u16 = 0x82;

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(rgba)?;
    Ok(())
}

/// A file-system-safe PNG name for a texture.
fn png_name(chunk: usize, t: &mtr_formats::texture::TextureInfo) -> String {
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

fn tex_cmd(cmd: TexCmd) -> Result<()> {
    use mtr_formats::dbl::Dbl;
    use mtr_formats::texture::{TexFormat, TextureSet};
    use std::collections::BTreeMap;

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
                let anim = mtr_formats::texture::AnimatedTexture::parse(c.data)?;
                let mut seen = std::collections::BTreeSet::new();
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
                let mut covered = std::collections::BTreeSet::new();
                for c in dbl
                    .chunks
                    .iter()
                    .filter(|c| c.kind == ANIMATED_TEXTURE_CHUNK)
                {
                    anim_chunks += 1;
                    let a = match mtr_formats::texture::AnimatedTexture::parse(c.data) {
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

fn read_file(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("reading {}", path.display()))
}

/// Printable ASCII strings of at least 4 characters, for a quick look at a chunk.
fn first_string(data: &[u8]) -> Option<String> {
    data.split(|&b| !(0x20..0x7F).contains(&b))
        .find(|s| s.len() >= 4)
        .map(|s| String::from_utf8_lossy(s).into_owned())
}

fn collect_dbls(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    collect_ext(dir, "dbl", out)
}

fn collect_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect_ext(&path, ext, out)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn dbl_cmd(cmd: DblCmd) -> Result<()> {
    use mtr_formats::dbl::Dbl;
    use std::collections::{BTreeMap, BTreeSet};

    match cmd {
        DblCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes).with_context(|| format!("parsing {}", file.display()))?;
            let h = &dbl.header;
            println!(
                "{}: platform {}, {} chunks, max chunk {:#x}",
                file.display(),
                dbl.platform_str(),
                h.chunk_count,
                h.max_chunk_size
            );
            println!(
                "{:>3}  {:>10}  kind    ver  flg  {:>9}  {:>9}  first string",
                "#", "offset", "size", "trimmed"
            );
            for (i, c) in dbl.chunks.iter().enumerate() {
                println!(
                    "{:>3}  {:#010x}  {:#06x}  {:>3}  {:>3}  {:>9}  {:>9}  {}",
                    i,
                    c.offset,
                    c.kind,
                    c.version,
                    c.flags,
                    c.data.len(),
                    c.trimmed().len(),
                    first_string(c.data).unwrap_or_default()
                );
            }
        }
        DblCmd::Extract { file, out } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes).with_context(|| format!("parsing {}", file.display()))?;
            fs::create_dir_all(&out)?;
            for (i, c) in dbl.chunks.iter().enumerate() {
                fs::write(out.join(format!("{i:03}_{:04x}.bin", c.kind)), c.trimmed())?;
            }
            println!("extracted {} chunks to {}", dbl.chunks.len(), out.display());
        }
        DblCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();

            #[derive(Default)]
            struct Stats {
                count: usize,
                bytes: u64,
                flags: BTreeSet<u16>,
                versions: BTreeSet<u16>,
                tags: BTreeSet<String>,
                example: Option<PathBuf>,
            }
            let mut kinds: BTreeMap<u16, Stats> = BTreeMap::new();
            let mut platforms: BTreeMap<String, usize> = BTreeMap::new();
            let mut failures = Vec::new();
            let mut max_mismatch = 0;

            for f in &files {
                let bytes = read_file(f)?;
                match Dbl::parse(&bytes) {
                    Ok(dbl) => {
                        *platforms.entry(dbl.platform_str()).or_default() += 1;
                        let max = dbl.chunks.iter().map(|c| c.data.len()).max().unwrap_or(0);
                        if max as u32 != dbl.header.max_chunk_size {
                            max_mismatch += 1;
                        }
                        for c in &dbl.chunks {
                            let s = kinds.entry(c.kind).or_default();
                            s.count += 1;
                            s.bytes += c.data.len() as u64;
                            s.flags.insert(c.flags);
                            s.versions.insert(c.version);
                            s.tags.insert(c.tag.clone());
                            s.example.get_or_insert_with(|| f.clone());
                        }
                    }
                    Err(e) => failures.push(format!("{}: {e}", f.display())),
                }
            }

            println!(
                "{} files, {} parsed, {} failed",
                files.len(),
                files.len() - failures.len(),
                failures.len()
            );
            println!("platforms: {platforms:?}");
            println!("files where header max_chunk_size != largest chunk: {max_mismatch}");
            for f in &failures {
                println!("  FAIL {f}");
            }
            println!("\n kind    count      total MB  versions  flags      tags      example");
            for (kind, s) in &kinds {
                let example = s
                    .example
                    .as_ref()
                    .and_then(|p| p.strip_prefix(&dir).ok())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                println!(
                    "{kind:#06x}  {:>6}  {:>12.2}  {:<8}  {:<9}  {:<8}  {example}",
                    s.count,
                    s.bytes as f64 / 1_048_576.0,
                    format!("{:x?}", s.versions),
                    format!("{:?}", s.flags),
                    format!("{:?}", s.tags),
                );
            }
        }
    }
    Ok(())
}

const MATERIAL_CHUNK: u16 = 0x67;
const ANIMATED_TEXTURE_CHUNK: u16 = 0x87;
const SKINNED_MESH_CHUNK: u16 = 0x23;
const MODEL_MATERIALS_CHUNK: u16 = 0x29;

/// Everything in one .dbl that is needed to texture its meshes.
struct Scene<'a> {
    textures: Option<mtr_formats::texture::TextureSet<'a>>,
    texture_sets: usize,
    materials: Vec<mtr_formats::material::Material>,
    /// One entry per mesh chunk, in file order.
    meshes: Vec<Vec<mtr_formats::mesh::Model>>,
    /// One entry per 0x29 chunk, in file order.
    model_lists: Vec<Vec<Vec<u32>>>,
    /// Skeletons found after the models in 0x23 chunks.
    skeletons: Vec<Vec<mtr_formats::skeleton::Bone>>,
    /// Animated textures (0x87), keyed by their placeholder's texture index.
    animated: std::collections::BTreeMap<u32, mtr_formats::texture::AnimatedTexture<'a>>,
}

impl Scene<'_> {
    /// Decodes texture `index`; animated placeholders use `frame` (wrapping).
    fn texture_rgba(&self, index: u16, frame: usize) -> Option<(u32, u32, Vec<u8>)> {
        let set = self.textures.as_ref()?;
        let info = set.textures.get(index as usize)?;
        if info.is_animated() {
            let anim = self.animated.get(&(index as u32))?;
            let f = frame % anim.frames.len().max(1);
            let t = anim.frames.get(f)?;
            return Some((t.width, t.height, anim.decode_frame(f).ok()?));
        }
        Some((info.width, info.height, set.decode_rgba(info).ok()?))
    }
}

fn load_scene(bytes: &[u8]) -> Result<Scene<'_>> {
    use mtr_formats::{dbl::Dbl, material, mesh, texture::TextureSet};
    use std::collections::BTreeMap;
    let dbl = Dbl::parse(bytes)?;
    let mut s = Scene {
        textures: None,
        texture_sets: 0,
        materials: Vec::new(),
        meshes: Vec::new(),
        model_lists: Vec::new(),
        animated: BTreeMap::new(),
        skeletons: Vec::new(),
    };
    let mut material_chunks = 0;
    for c in &dbl.chunks {
        match c.kind {
            TEXTURE_CHUNK => {
                s.texture_sets += 1;
                if s.textures.is_none() {
                    s.textures = Some(TextureSet::parse(c.data)?);
                }
            }
            ANIMATED_TEXTURE_CHUNK => {
                let a = mtr_formats::texture::AnimatedTexture::parse(c.data)?;
                s.animated.insert(a.texture, a);
            }
            MATERIAL_CHUNK => {
                material_chunks += 1;
                s.materials = material::parse_materials(c.data)?;
            }
            MODEL_MATERIALS_CHUNK => s
                .model_lists
                .push(material::parse_model_texture_lists(c.data)?),
            k if is_mesh_chunk(k) => {
                s.meshes.push(mesh::parse_models(c.data)?);
                if k == SKINNED_MESH_CHUNK {
                    if let Some(sk) = mtr_formats::skeleton::parse_skeleton(c.data)? {
                        s.skeletons.push(sk);
                    }
                }
            }
            _ => {}
        }
    }
    if material_chunks > 1 {
        bail!("{material_chunks} material chunks in one file");
    }
    Ok(s)
}

fn mat_cmd(cmd: MatCmd) -> Result<()> {
    use std::collections::{BTreeMap, BTreeSet};
    match cmd {
        MatCmd::List { file } => {
            let bytes = read_file(&file)?;
            let s = load_scene(&bytes)?;
            let tex_name = |i: u16| {
                s.textures
                    .as_ref()
                    .and_then(|t| t.textures.get(i as usize))
                    .map_or("<missing>".to_string(), |t| t.name.clone())
            };
            for (i, m) in s.materials.iter().enumerate() {
                if m.layers.is_empty() {
                    println!("{i:>4}  (none)");
                }
                for (k, l) in m.layers.iter().enumerate() {
                    println!(
                        "{:>4}{} tex {:>3}  flags {:02x} {:02x?}  colour {:08x}  {:<32}  {}",
                        if k == 0 { i.to_string() } else { String::new() },
                        if k == 0 { " " } else { "+" },
                        l.texture,
                        l.flags_03,
                        l.flags_04,
                        l.color,
                        l.name,
                        tex_name(l.texture)
                    );
                }
            }
        }
        MatCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let (mut n_files, mut n_mats, mut n_groups) = (0usize, 0usize, 0usize);
            let (mut lists_checked, mut lists_match) = (0usize, 0usize);
            let mut layer_counts: BTreeMap<usize, usize> = BTreeMap::new();
            let mut group_flags: BTreeMap<(u32, u32), usize> = BTreeMap::new();
            let mut problems: Vec<String> = Vec::new();
            for f in &files {
                let bytes = read_file(f)?;
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let s = match load_scene(&bytes) {
                    Ok(s) => s,
                    Err(e) => {
                        problems.push(format!("{rel}: {e:#}"));
                        continue;
                    }
                };
                if s.materials.is_empty() && s.meshes.is_empty() {
                    continue;
                }
                n_files += 1;
                if s.texture_sets > 1 {
                    problems.push(format!("{rel}: {} texture sets", s.texture_sets));
                }
                let tex_count = s.textures.as_ref().map_or(0, |t| t.textures.len());
                n_mats += s.materials.len();
                for (i, m) in s.materials.iter().enumerate() {
                    *layer_counts.entry(m.layers.len()).or_default() += 1;
                    for l in &m.layers {
                        if l.texture as usize >= tex_count {
                            problems.push(format!(
                                "{rel}: material {i} uses texture {} of {tex_count}",
                                l.texture
                            ));
                        }
                    }
                }
                if s.meshes.len() != s.model_lists.len() {
                    problems.push(format!(
                        "{rel}: {} mesh chunks but {} 0x29 chunks",
                        s.meshes.len(),
                        s.model_lists.len()
                    ));
                }
                for (models, lists) in s.meshes.iter().zip(&s.model_lists) {
                    if models.len() != lists.len() {
                        problems.push(format!(
                            "{rel}: {} models but {} material lists",
                            models.len(),
                            lists.len()
                        ));
                        continue;
                    }
                    for (mi, (m, list)) in models.iter().zip(lists).enumerate() {
                        let mut used = BTreeSet::new();
                        for p in &m.parts {
                            for g in &p.groups {
                                n_groups += 1;
                                *group_flags.entry((g.flags, g.unknown_04)).or_default() += 1;
                                if g.material as usize >= s.materials.len() {
                                    problems.push(format!(
                                        "{rel}: model {mi} group uses material {} of {}",
                                        g.material,
                                        s.materials.len()
                                    ));
                                }
                                // 0x29 lists the textures of every layer of the model's materials.
                                if let Some(mat) = s.materials.get(g.material as usize) {
                                    used.extend(mat.layers.iter().map(|l| l.texture as u32));
                                }
                            }
                        }
                        lists_checked += 1;
                        if used == list.iter().copied().collect::<BTreeSet<_>>() {
                            lists_match += 1;
                        } else if problems.len() < 200 {
                            problems.push(format!(
                                "{rel}: model {mi} {:?} groups use {used:?}, 0x29 says {list:?}",
                                m.name
                            ));
                        }
                    }
                }
            }
            println!(
                "{n_files} files with materials or meshes, {n_mats} materials, {n_groups} groups"
            );
            println!("layers per material: {layer_counts:?}");
            println!("0x29 texture lists matching the groups' material textures: {lists_match} of {lists_checked}");
            println!(
                "group (flags, +0x04): {}",
                group_flags
                    .iter()
                    .map(|((a, b), n)| format!("({a:#x},{b}):{n}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            // List mismatches are informational (0x29 uses its own numbering); the rest are errors.
            let (lists, errors): (Vec<_>, Vec<_>) =
                problems.iter().partition(|p| p.contains("0x29 says"));
            println!(
                "{} errors, {} 0x29 list mismatches (first 200 kept)",
                errors.len(),
                lists.len()
            );
            for p in errors.iter().take(15) {
                println!("  ERROR {p}");
            }
            let (empty, other): (Vec<&String>, Vec<&String>) = lists
                .iter()
                .copied()
                .partition(|p| p.contains("groups use {}"));
            println!("  {} from models with no geometry; others:", empty.len());
            for p in other.iter().take(10) {
                println!("  list  {p}");
            }
        }
    }
    Ok(())
}

fn skel_cmd(cmd: SkelCmd) -> Result<()> {
    use mtr_formats::{dbl::Dbl, skeleton::parse_skeleton};
    use std::collections::BTreeMap;
    match cmd {
        SkelCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = Dbl::parse(&bytes)?;
            for (ci, c) in dbl
                .chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.kind == SKINNED_MESH_CHUNK)
            {
                let Some(bones) = parse_skeleton(c.data)? else {
                    println!("chunk {ci}: no skeleton");
                    continue;
                };
                println!("chunk {ci}: {} bones", bones.len());
                // Depth = number of parent hops to record 0 (guarding against cycles).
                for (i, b) in bones.iter().enumerate() {
                    let (mut depth, mut p) = (0, i);
                    while p != 0 && depth < bones.len() {
                        p = bones[p].parent as usize;
                        depth += 1;
                    }
                    let [x, y, z] = b.position();
                    println!(
                        "  {i:>3} {:indent$}{:<16} grp {:>2} {}  pos ({x:>7.3}, {y:>7.3}, {z:>7.3})",
                        "",
                        b.name,
                        b.group,
                        if b.percent > 0 { format!("{:>3}%", b.percent) } else { "    ".into() },
                        indent = depth * 2
                    );
                }
            }
        }
        SkelCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let mut palette_entries = 0usize;
            let (mut chunks, mut with, mut bones_total, mut max_err, mut worst) =
                (0, 0, 0, 0f32, String::new());
            let mut sizes: BTreeMap<usize, usize> = BTreeMap::new();
            let mut problems = Vec::new();
            for f in &files {
                let bytes = read_file(f)?;
                let dbl = Dbl::parse(&bytes)?;
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                for c in dbl.chunks.iter().filter(|c| c.kind == SKINNED_MESH_CHUNK) {
                    chunks += 1;
                    match parse_skeleton(c.data) {
                        Ok(None) => {}
                        Ok(Some(bones)) => {
                            with += 1;
                            bones_total += bones.len();
                            // Every bone palette entry must name a bone of this skeleton.
                            if let Ok(models) = mtr_formats::mesh::parse_models(c.data) {
                                for p in models.iter().flat_map(|m| &m.parts) {
                                    for &b in p.palettes.iter().flatten() {
                                        palette_entries += 1;
                                        if b as usize >= bones.len() {
                                            problems.push(format!(
                                                "{rel}: palette names bone {b} of {}",
                                                bones.len()
                                            ));
                                        }
                                    }
                                }
                            }
                            *sizes.entry(bones.len() / 50 * 50).or_default() += 1;
                            for b in &bones {
                                // How far bind × inverse_bind is from identity.
                                let mut err = 0f32;
                                for i in 0..4 {
                                    for j in 0..4 {
                                        let v: f32 = (0..4)
                                            .map(|k| b.bind[i][k] * b.inverse_bind[k][j])
                                            .sum();
                                        err = err.max((v - if i == j { 1.0 } else { 0.0 }).abs());
                                    }
                                }
                                if err > max_err {
                                    max_err = err;
                                    worst = format!("{rel} {:?}", b.name);
                                }
                            }
                        }
                        Err(e) => problems.push(format!("{rel}: {e}")),
                    }
                }
            }
            println!(
                "{chunks} 0x23 chunks, {with} with skeletons, {bones_total} bones, \
                 {palette_entries} palette entries checked, {} problems",
                problems.len()
            );
            println!("bone counts (bucketed by 50): {sizes:?}");
            println!("largest |bind × inverse_bind − I|: {max_err:.4} ({worst})");
            for p in problems.iter().take(15) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}

const ANIM_CHUNK: u16 = 0x100;
const ACTION_NAMES_CHUNK: u16 = 0x102;

fn load_anim_set(bytes: &[u8]) -> Result<mtr_formats::anim::AnimSet> {
    let dbl = mtr_formats::dbl::Dbl::parse(bytes)?;
    let c = dbl
        .chunks
        .iter()
        .find(|c| c.kind == ANIM_CHUNK)
        .context("no 0x100 animation chunk")?;
    Ok(mtr_formats::anim::parse_animations(c.data)?)
}

fn anim_cmd(cmd: AnimCmd) -> Result<()> {
    use mtr_formats::anim::{parse_action_names, Channel};
    use std::collections::BTreeMap;
    let key_count = |a: &mtr_formats::anim::Animation| -> usize {
        a.tracks
            .iter()
            .flat_map(|t| t.channels.iter())
            .map(|c| if let Channel::Keys(k) = c { k.len() } else { 0 })
            .sum()
    };
    match cmd {
        AnimCmd::List { file } => {
            let bytes = read_file(&file)?;
            let dbl = mtr_formats::dbl::Dbl::parse(&bytes)?;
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
                    let dbl = mtr_formats::dbl::Dbl::parse(&bytes)?;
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

const NODES_CHUNK: u16 = 0x60;
const COLLISION_CHUNK: u16 = 0x280;

/// Sanity counts over collision triangles, for `world scan`.
#[derive(Default)]
struct CollisionStats {
    levels: usize,
    objects: usize,
    triangles: usize,
    normal_not_unit: usize,
    degenerate: usize,
    normal_disagrees: usize,
    outside_bbox: usize,
    winding_matches_normal: usize,
    winding_opposes_normal: usize,
    object_flags: std::collections::BTreeMap<u32, usize>,
    surfaces: std::collections::BTreeMap<u8, usize>,
    objects_per_level: std::collections::BTreeMap<usize, usize>,
}

impl CollisionStats {
    fn add_level(&mut self, objs: &[mtr_formats::collision::CollisionObject]) {
        self.levels += 1;
        *self.objects_per_level.entry(objs.len()).or_default() += 1;
        for o in objs {
            self.objects += 1;
            *self.object_flags.entry(o.flags).or_default() += 1;
            for tri in &o.triangles {
                self.triangles += 1;
                *self.surfaces.entry(tri.surface()).or_default() += 1;
                let n = tri.normal;
                if ((n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() - 1.0).abs() > 1e-3 {
                    self.normal_not_unit += 1;
                }
                let [a, b, c] = tri.vertices;
                let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let x = [
                    e1[1] * e2[2] - e1[2] * e2[1],
                    e1[2] * e2[0] - e1[0] * e2[2],
                    e1[0] * e2[1] - e1[1] * e2[0],
                ];
                let xl = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
                if xl < 1e-9 {
                    self.degenerate += 1;
                } else {
                    let d = (x[0] * n[0] + x[1] * n[1] + x[2] * n[2]) / xl;
                    if d > 0.99 {
                        self.winding_matches_normal += 1;
                    } else if d < -0.99 {
                        self.winding_opposes_normal += 1;
                    } else {
                        self.normal_disagrees += 1;
                    }
                }
                let eps = 0.01;
                let outside = tri.vertices.iter().any(|v| {
                    (0..3).any(|k| v[k] < o.bbox_min[k] - eps || v[k] > o.bbox_max[k] + eps)
                });
                if outside {
                    self.outside_bbox += 1;
                }
            }
        }
    }

    fn print(&self) {
        println!(
            "collision: {} levels, {} objects, {} triangles",
            self.levels, self.objects, self.triangles
        );
        println!(
            "  normal not unit {}, degenerate {}, normal disagrees with vertices {}, outside object bbox {}",
            self.normal_not_unit, self.degenerate, self.normal_disagrees, self.outside_bbox
        );
        println!(
            "  vertex winding vs normal: matches {}, opposite {}",
            self.winding_matches_normal, self.winding_opposes_normal
        );
        println!("  object flags {:x?}", self.object_flags);
        println!("  objects per level {:?}", self.objects_per_level);
        println!("  surface byte (tag >> 24): {:?}", self.surfaces);
    }
}

/// A level's nodes and models (all mesh chunks, concatenated in file order).
fn load_world(
    bytes: &[u8],
) -> Result<Option<(Vec<mtr_formats::node::Node>, Vec<mtr_formats::mesh::Model>)>> {
    let dbl = mtr_formats::dbl::Dbl::parse(bytes)?;
    let Some(c) = dbl.chunks.iter().find(|c| c.kind == NODES_CHUNK) else {
        return Ok(None);
    };
    let nodes = mtr_formats::node::parse_nodes(c.data)?;
    let mut models = Vec::new();
    for c in dbl.chunks.iter().filter(|c| is_mesh_chunk(c.kind)) {
        models.extend(mtr_formats::mesh::parse_models(c.data)?);
    }
    Ok(Some((nodes, models)))
}

fn part0_triangles(m: &mtr_formats::mesh::Model) -> usize {
    m.parts.first().map_or(0, |p| {
        p.draws.iter().map(|d| d.triangles(&p.indices).len()).sum()
    })
}

fn world_cmd(cmd: WorldCmd) -> Result<()> {
    use mtr_formats::node::{is_placeholder, NO_MODEL};
    match cmd {
        WorldCmd::List { file } => {
            let bytes = read_file(&file)?;
            let (nodes, models) =
                load_world(&bytes)?.context("this file has no scene nodes (chunk 0x60)")?;
            println!("{} nodes, {} models", nodes.len(), models.len());
            for (i, n) in nodes.iter().enumerate() {
                let [x, y, z] = n.position();
                let model = match models.get(n.model as usize) {
                    Some(m) if is_placeholder(&m.name, part0_triangles(m)) => {
                        format!("placeholder {}", m.name)
                    }
                    Some(m) => m.name.clone(),
                    None if n.model == NO_MODEL => "-".into(),
                    None => format!("BAD model {}", n.model),
                };
                println!(
                    "{i:>5}  {:<32} flags {:#05x} kind {:#04x}  pos ({x:>8.2}, {y:>8.2}, {z:>8.2})  {model}",
                    n.name, n.flags, n.kind
                );
            }
        }
        WorldCmd::Scan { dir } => {
            let mut files = Vec::new();
            collect_dbls(&dir, &mut files)?;
            files.sort();
            let (mut levels, mut nodes_total, mut drawn, mut placeholders, mut no_model) =
                (0, 0, 0, 0, 0);
            let mut col = CollisionStats::default();
            let mut problems = Vec::new();
            for f in &files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                let (nodes, models) = match load_world(&bytes) {
                    Ok(Some(w)) => w,
                    Ok(None) => continue,
                    Err(e) => {
                        problems.push(format!("{rel}: {e:#}"));
                        continue;
                    }
                };
                levels += 1;
                nodes_total += nodes.len();
                let mut used = vec![false; models.len()];
                for n in &nodes {
                    match models.get(n.model as usize) {
                        Some(m) => {
                            used[n.model as usize] = true;
                            if is_placeholder(&m.name, part0_triangles(m)) {
                                placeholders += 1;
                            } else {
                                drawn += 1;
                            }
                        }
                        None if n.model == NO_MODEL => no_model += 1,
                        None => problems.push(format!(
                            "{rel}: node {:?} names model {} of {}",
                            n.name,
                            n.model,
                            models.len()
                        )),
                    }
                    if n.transform.iter().flatten().any(|v| !v.is_finite()) {
                        problems.push(format!(
                            "{rel}: node {:?} has a non-finite transform",
                            n.name
                        ));
                    }
                }
                // Collision (chunk 0x280): geometry checks on every triangle.
                let dbl = mtr_formats::dbl::Dbl::parse(&bytes)?;
                if let Some(c) = dbl.chunks.iter().find(|c| c.kind == COLLISION_CHUNK) {
                    match mtr_formats::collision::parse_collision(c.data) {
                        Ok(objs) => col.add_level(&objs),
                        Err(e) => problems.push(format!("{rel}: collision: {e}")),
                    }
                }
                let unused = used.iter().filter(|u| !**u).count();
                if unused > 0 {
                    problems.push(format!(
                        "{rel}: {unused} of {} models are placed by no node",
                        models.len()
                    ));
                }
            }
            println!(
                "{levels} levels, {nodes_total} nodes: {drawn} place drawable models, {placeholders} place placeholders, {no_model} have no model; {} problems",
                problems.len()
            );
            col.print();
            for p in problems.iter().take(20) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}
