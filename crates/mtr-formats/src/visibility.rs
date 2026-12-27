//! Visibility regions: `.dbl` chunks `0x69` (regions) and `0x68` (which scene nodes each one holds).
//!
//! A level is cut into boxes (`VIS_Music`, `VIS_mainFoyer`, …). Each lists the other regions that can
//! be seen from it, so scenery made for one room's windows is not drawn in another room it sticks
//! into. The last region, `_REST_OF_WORLD_`, is everything outside the boxes: its nodes are always
//! drawn, and from it every region is seen.
//!
//! ```text
//! 0x69: u16 count, u16 1, u32 offset[count], then regions
//!   0x00 f32[3] min, 0x0C f32[3] max    level space, around the turned box
//!   0x18 char[32] name
//!   0x3C f32[3] min, 0x48 f32[3] max    the box itself, about its centre
//!   0x54 f32[9] rotation (row vectors), 0x78 f32[3] centre
//!   0x88 u32 branch                     this region's place among the tree's branches
//!   0x8C i32 -1
//!   0x90 u32 n, 0x94 n × (u32 region, u32 0)   regions seen from here, itself left out
//!
//! 0x68: a tree of 24-byte records, the root first
//!   i32 node (a leaf's 0x60 index), i32 child, i32 sibling, i32 parent (offsets, -1 none),
//!   u32 0, u32 type: low 4 bits 0 leaf, 1 box (f32[6] bounds follow), 2 group;
//!   high bits are flags (not decoded; 0x20000000 on skies, 0x40000000 on a region's branch)
//! ```
//!
//! The root's children are the branches, one per region. Nodes in no branch (actors, triggers,
//! markers) have no region.

use thiserror::Error;

pub const CHUNK_TREE: u16 = 0x68;
pub const CHUNK_REGIONS: u16 = 0x69;

#[derive(Debug, Error)]
pub enum VisError {
    #[error("read past end of chunk at {0:#x}")]
    Eof(usize),
    #[error("{branches} tree branches for {regions} regions")]
    Branches { branches: usize, regions: usize },
    #[error("region {0} points at a region or branch that isn't there")]
    BadIndex(usize),
    #[error("tree record {0:#x} is reached twice")]
    Loop(usize),
    #[error("tree record {0:#x} has an unknown type {1:#x}")]
    Type(usize, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub name: String,
    /// Bounds in level space.
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// The box about its centre, before turning.
    pub local_min: [f32; 3],
    pub local_max: [f32; 3],
    /// Row `i` is where local axis `i` points in level space.
    pub rotation: [[f32; 3]; 3],
    pub centre: [f32; 3],
    pub branch: u32,
    /// Regions seen from here, without this one.
    pub sees: Vec<u32>,
}

impl Region {
    pub fn contains(&self, p: [f32; 3]) -> bool {
        let d = [0, 1, 2].map(|i| p[i] - self.centre[i]);
        (0..3).all(|a| {
            let r = self.rotation[a];
            let v = d[0] * r[0] + d[1] * r[1] + d[2] * r[2];
            v >= self.local_min[a] && v <= self.local_max[a]
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Visibility {
    pub regions: Vec<Region>,
    /// Region of each `0x60` node (index into `regions`), `None` where the tree leaves it out.
    pub node_region: Vec<Option<u32>>,
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, VisError> {
    o.checked_add(4)
        .and_then(|e| d.get(o..e))
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(VisError::Eof(o))
}

fn vec3_at(d: &[u8], o: usize) -> Result<[f32; 3], VisError> {
    let mut v = [0.0; 3];
    for (i, x) in v.iter_mut().enumerate() {
        *x = f32::from_bits(u32_at(d, o + i * 4)?);
    }
    Ok(v)
}

fn region(d: &[u8], o: usize) -> Result<Region, VisError> {
    let raw = d.get(o + 0x18..o + 0x38).ok_or(VisError::Eof(o + 0x18))?;
    let len = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let n = u32_at(d, o + 0x90)? as usize;
    if n > d.len() / 8 {
        return Err(VisError::Eof(o + 0x90));
    }
    Ok(Region {
        name: String::from_utf8_lossy(&raw[..len]).into_owned(),
        min: vec3_at(d, o)?,
        max: vec3_at(d, o + 0x0C)?,
        local_min: vec3_at(d, o + 0x3C)?,
        local_max: vec3_at(d, o + 0x48)?,
        rotation: [
            vec3_at(d, o + 0x54)?,
            vec3_at(d, o + 0x60)?,
            vec3_at(d, o + 0x6C)?,
        ],
        centre: vec3_at(d, o + 0x78)?,
        branch: u32_at(d, o + 0x88)?,
        sees: (0..n)
            .map(|i| u32_at(d, o + 0x94 + i * 8))
            .collect::<Result<_, _>>()?,
    })
}

impl Visibility {
    /// Reads both chunks; `node_count` is the level's number of `0x60` nodes.
    pub fn parse(regions: &[u8], tree: &[u8], node_count: usize) -> Result<Self, VisError> {
        let count = (u32_at(regions, 0)? & 0xFFFF) as usize;
        let regions = (0..count)
            .map(|i| region(regions, u32_at(regions, 4 + i * 4)? as usize))
            .collect::<Result<Vec<_>, _>>()?;
        let mut of_branch = vec![None; count];
        for (i, r) in regions.iter().enumerate() {
            match of_branch.get_mut(r.branch as usize) {
                Some(slot @ None) => *slot = Some(i as u32),
                _ => return Err(VisError::BadIndex(i)),
            }
            if r.sees.iter().any(|&s| s as usize >= count) {
                return Err(VisError::BadIndex(i));
            }
        }

        let mut node_region = vec![None; node_count];
        let mut seen = vec![false; tree.len() / 4 + 1];
        let mut visit = |o: usize| match seen.get_mut(o / 4) {
            Some(s @ false) => {
                *s = true;
                Ok(())
            }
            Some(_) => Err(VisError::Loop(o)),
            None => Err(VisError::Eof(o)),
        };
        // The root's own children are the branches.
        let mut branches = Vec::new();
        let mut at = u32_at(tree, 4)?;
        while at != u32::MAX {
            visit(at as usize)?;
            branches.push(at as usize);
            at = u32_at(tree, at as usize + 8)?;
        }
        if branches.len() != count {
            return Err(VisError::Branches {
                branches: branches.len(),
                regions: count,
            });
        }
        for (&top, &region) in branches.iter().zip(&of_branch) {
            let mut todo = vec![u32_at(tree, top + 4)?];
            while let Some(o) = todo.pop() {
                if o == u32::MAX {
                    continue;
                }
                let o = o as usize;
                visit(o)?;
                let kind = u32_at(tree, o + 20)?;
                match kind & 0xF {
                    0 => {
                        let n = u32_at(tree, o)? as usize;
                        *node_region.get_mut(n).ok_or(VisError::Eof(o))? = region;
                    }
                    1 | 2 => {}
                    _ => return Err(VisError::Type(o, kind)),
                }
                todo.push(u32_at(tree, o + 8)?);
                todo.push(u32_at(tree, o + 4)?);
            }
        }
        Ok(Self {
            regions,
            node_region,
        })
    }

    /// Which regions are drawn from `eye`: the ones it is in, what they see, and the rest of the
    /// world. Guessed: overlapping boxes add up.
    pub fn seen_from(&self, eye: [f32; 3]) -> Vec<bool> {
        let last = self.regions.len().saturating_sub(1);
        let mut seen = vec![false; self.regions.len()];
        let mut inside = false;
        for (i, r) in self.regions[..last].iter().enumerate() {
            if r.contains(eye) {
                inside = true;
                seen[i] = true;
                for &s in &r.sees {
                    seen[s as usize] = true;
                }
            }
        }
        if let (false, Some(rest)) = (inside, self.regions.last()) {
            for &s in &rest.sees {
                seen[s as usize] = true;
            }
        }
        if let Some(s) = seen.last_mut() {
            *s = true;
        }
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &mut Vec<u8>, v: &[u32]) {
        v.iter().for_each(|x| d.extend(x.to_le_bytes()));
    }

    /// Regions A (x 0..10), B (x 20..30) and the rest; only A sees B. Branches run B, A, rest.
    fn chunks() -> (Vec<u8>, Vec<u8>) {
        let f = f32::to_bits;
        let mut recs = Vec::new();
        for (name, x, half, branch, sees) in [
            ("A", 5.0, 5.0, 1u32, vec![1u32]),
            ("B", 25.0, 5.0, 0, vec![]),
            ("_REST_OF_WORLD_", 0.0, 1e30, 2, vec![0, 1]),
        ] {
            let mut r = Vec::new();
            put(&mut r, &[f(x - half), f(-half), f(-half)]);
            put(&mut r, &[f(x + half), f(half), f(half)]);
            let mut n = name.as_bytes().to_vec();
            n.resize(32, 0);
            r.extend(n);
            put(&mut r, &[0, f(-half), f(-half), f(-half)]);
            put(&mut r, &[f(half), f(half), f(half)]);
            for a in 0..9 {
                put(&mut r, &[f(if a % 4 == 0 { 1.0 } else { 0.0 })]);
            }
            put(&mut r, &[f(x), 0, 0, 0, branch, u32::MAX]);
            put(&mut r, &[sees.len() as u32]);
            sees.iter().for_each(|&s| put(&mut r, &[s, 0]));
            recs.push(r);
        }
        let mut d = Vec::new();
        put(&mut d, &[0x1_0003]);
        let mut at = 16;
        for r in &recs {
            put(&mut d, &[at]);
            at += r.len() as u32;
        }
        recs.iter().for_each(|r| d.extend(r));

        let no = u32::MAX;
        let mut t = Vec::new();
        put(&mut t, &[0, 24, no, no, 0, 2]); // root
        put(&mut t, &[0, 48, 72, 0, 0, 0x4000_0002]); // branch 0
        put(&mut t, &[7, no, no, 24, 0, 0]); //   node 7
        put(&mut t, &[0, 96, 144, 0, 0, 0x4000_0002]); // branch 1
        put(&mut t, &[3, no, 120, 72, 0, 0]); //   nodes 3
        put(&mut t, &[4, no, no, 72, 0, 0]); //   and 4
        put(&mut t, &[0, 168, no, 0, 0, 2]); // the rest
        put(&mut t, &[0, no, no, 144, 0, 0]); //   node 0
        (d, t)
    }

    #[test]
    fn nodes_get_their_region_and_regions_see_each_other() {
        let (r, t) = chunks();
        let v = Visibility::parse(&r, &t, 8).unwrap();
        assert_eq!(v.regions[0].name, "A");
        let of = |n: usize| v.node_region[n];
        assert_eq!(
            [of(0), of(3), of(4), of(7), of(5)],
            [Some(2), Some(0), Some(0), Some(1), None]
        );
        assert_eq!(v.seen_from([5.0, 0.0, 0.0]), [true, true, true]);
        assert_eq!(v.seen_from([25.0, 0.0, 0.0]), [false, true, true]);
        assert_eq!(v.seen_from([99.0, 0.0, 0.0]), [true, true, true]);
    }

    #[test]
    fn bad_data_is_an_error() {
        let (r, t) = chunks();
        assert!(Visibility::parse(&r[..r.len() - 12], &t, 8).is_err());
        assert!(Visibility::parse(&r, &t[..t.len() - 8], 8).is_err());
        assert!(Visibility::parse(&r, &t, 4).is_err());
        let mut looped = t.clone();
        looped[104..108].copy_from_slice(&96u32.to_le_bytes());
        assert!(matches!(
            Visibility::parse(&r, &looped, 8),
            Err(VisError::Loop(96))
        ));
    }
}
