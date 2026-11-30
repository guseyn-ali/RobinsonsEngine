use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;

use anyhow::{bail, Context, Result};
use mtr_formats::dbl::Dbl;
use mtr_formats::mesh::parse_models;

use crate::anim::load_anim_set;
use crate::common::{collect_dbls, is_mesh_chunk, load_scene, read_file, write_png};
use crate::{render, MeshCmd};

pub fn run(cmd: MeshCmd) -> Result<()> {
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
