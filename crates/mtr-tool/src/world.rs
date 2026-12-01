use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result};
use mtr_formats::ap::ApFile;
use mtr_formats::node::{is_placeholder, NO_MODEL};

use crate::common::{collect_dbls, is_mesh_chunk, read_file};
use crate::WorldCmd;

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
    object_flags: BTreeMap<u32, usize>,
    surfaces: BTreeMap<u8, usize>,
    objects_per_level: BTreeMap<usize, usize>,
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

pub fn run(cmd: WorldCmd) -> Result<()> {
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
        WorldCmd::Scripts { file } => {
            let ap_path = file.with_extension("AP");
            let ap_text = std::fs::read_to_string(&ap_path)
                .with_context(|| format!("reading {}", ap_path.display()))?;
            let ap = ApFile::parse(&ap_text)?;

            let bytes = read_file(&file)?;
            let dbl = mtr_formats::dbl::Dbl::parse(&bytes)?;
            let nodes = dbl
                .chunks
                .iter()
                .find(|c| c.kind == NODES_CHUNK)
                .map(|c| mtr_formats::node::parse_nodes(c.data))
                .transpose()?
                .unwrap_or_default();
            let node_names: HashSet<String> =
                nodes.iter().map(|n| n.name.to_ascii_lowercase()).collect();

            let mut scripted = 0usize;
            for sec in &ap.sections {
                let Some(script) = sec.script() else {
                    continue;
                };
                scripted += 1;
                let class = sec.class().unwrap_or("-");
                let in_nodes = if node_names.contains(&sec.name.to_ascii_lowercase()) {
                    "node"
                } else {
                    "ap-only"
                };
                let params: Vec<String> =
                    sec.ai_params().map(|(k, v)| format!("{k}={v}")).collect();
                println!(
                    "  {:28} [{in_nodes:7}, {class:10}] -> {:24} ({})",
                    sec.name,
                    script,
                    params.join(", ")
                );
            }
            println!(
                "{}: {} AP sections, {scripted} with scripts, {} 0x60 nodes",
                file.file_name().unwrap_or_default().to_string_lossy(),
                ap.sections.len(),
                nodes.len()
            );
        }
    }
    Ok(())
}
