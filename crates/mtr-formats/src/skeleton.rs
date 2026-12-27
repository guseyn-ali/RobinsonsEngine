//! Skeletons: the bone records that follow the models in a `0x23` mesh chunk.
//!
//! There is no header. The records start where the last model ends (model offset +
//! model size, see [`crate::mesh`]) and run to the end of the chunk, apart from up to
//! 0x1F bytes of `0xEE` padding. 170 of the 190 shipped `0x23` chunks have one.
//!
//! ```text
//! Bone (0xF0 bytes)
//!   0x00 f32[16] bind            bone -> model space, row-major, row-vector convention
//!                                (translation in the last row, as in D3D)
//!   0x40 f32[16] inverse_bind    inverse of `bind` (exact to ~0.005 for all but one
//!                                of 8,045 shipped bones)
//!   0x80 u32 first_child         index of a child, 0 = none
//!   0x84 u32 unknown_84
//!   0x8A u16 unknown_8a
//!   0xA0 f32[4] sphere           bounding sphere? (x, y, z, r)
//!   0xB0 char[16] name           truncated, e.g. "unscale thighle"
//!   0xC0 u32 unknown_c0          looks like a traversal link, not a sibling
//!   0xC4 u32 parent              index of the parent bone (record 0 is the root)
//!   0xC8 u8  group               body-part group: 2 spine, 3 head, 23 face, 31 helpers…
//!   0xC9 u8  index               this bone's index; in record 0 it is the bone count
//!   0xCA u8  per_axis            1 on "olxyz" helpers: the percents are for x, y, z
//!   0xCB u8[3] percent           how much of the followed bone's turn a helper takes
//!   0xCE u8  follows             the bone a helper follows
//!   0xCF u8  follows_too         a second followed bone (its percent is percent[1]), 0 = none
//! ```
//!
//! Parents do not always come before their children.

use thiserror::Error;

pub const BONE_SIZE: usize = 0xF0;

#[derive(Debug, Error)]
pub enum SkeletonError {
    #[error("read past end of chunk at {0:#x}")]
    Eof(usize),
    #[error("{0} bytes after the models are not whole bone records")]
    Ragged(usize),
    #[error("root says {said} bones, found {found}")]
    Count { said: u8, found: usize },
    #[error("bone {bone} has index {index}")]
    Index { bone: usize, index: u8 },
    #[error("bone {bone} has parent {parent} of {count}")]
    Parent {
        bone: usize,
        parent: u32,
        count: usize,
    },
    #[error("bone {bone} follows bone {follows} of {count}")]
    Follows {
        bone: usize,
        follows: u8,
        count: usize,
    },
}

pub type Mat4 = [[f32; 4]; 4];

#[derive(Debug, Clone, PartialEq)]
pub struct Bone {
    pub name: String,
    pub bind: Mat4,
    pub inverse_bind: Mat4,
    pub first_child: u32,
    pub parent: u32,
    pub group: u8,
    /// Helper bones only: how much of the followed bone's rotation this one takes. One
    /// number (`percent[0]`), or x, y, z when `per_axis` is set.
    pub percent: [u8; 3],
    pub per_axis: bool,
    pub follows: u8,
    /// A second bone to follow, by `percent[1]`; 0 = none.
    pub follows_too: u8,
    pub sphere: [f32; 4],
    pub unknown_84: u32,
    pub unknown_8a: u16,
    pub unknown_c0: u32,
}

impl Bone {
    /// A helper bone that follows part of another bone's rotation (`ol calfleft-40`).
    pub fn is_follower(&self) -> bool {
        self.per_axis || self.percent[0] > 0
    }

    /// Bind-pose position in model space (translation row of `bind`).
    pub fn position(&self) -> [f32; 3] {
        [self.bind[3][0], self.bind[3][1], self.bind[3][2]]
    }
}

fn get(d: &[u8], o: usize, n: usize) -> Result<&[u8], SkeletonError> {
    d.get(o..o.checked_add(n).ok_or(SkeletonError::Eof(o))?)
        .ok_or(SkeletonError::Eof(o))
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, SkeletonError> {
    Ok(u32::from_le_bytes(get(d, o, 4)?.try_into().unwrap()))
}

fn mat4(d: &[u8], o: usize) -> Result<Mat4, SkeletonError> {
    let mut m = [[0.0; 4]; 4];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = f32::from_bits(u32_at(d, o + (i * 4 + j) * 4)?);
        }
    }
    Ok(m)
}

/// End of the last model in a mesh chunk (where a skeleton would start).
fn models_end(d: &[u8]) -> Result<usize, SkeletonError> {
    let count = u16::from_le_bytes(get(d, 0, 2)?.try_into().unwrap()) as usize;
    let mut end = 4 + count * 4;
    for i in 0..count {
        let m = u32_at(d, 4 + i * 4)? as usize;
        end = end.max(m + u32_at(d, m + 0x84)? as usize);
    }
    Ok(end)
}

/// Parses the skeleton in a `0x23` chunk; `Ok(None)` if the chunk has none.
pub fn parse_skeleton(data: &[u8]) -> Result<Option<Vec<Bone>>, SkeletonError> {
    let start = models_end(data)?;
    // Strip the chunk's 0xEE tail padding.
    let end = data
        .iter()
        .rposition(|&b| b != 0xEE)
        .map_or(0, |p| p + 1)
        .max(start);
    let tail = end - start;
    // Bone records end in zero bytes, so stripping 0xEE never eats into them; but a
    // record may be followed by up to 0x1F padding bytes that are not 0xEE-only if the
    // trim above stopped early. Allow only whole records.
    if tail == 0 {
        return Ok(None);
    }
    if tail % BONE_SIZE != 0 {
        return Err(SkeletonError::Ragged(tail));
    }
    let count = tail / BONE_SIZE;
    let mut bones = Vec::with_capacity(count);
    for b in 0..count {
        let r = start + b * BONE_SIZE;
        let rec = get(data, r, BONE_SIZE)?;
        let name = &rec[0xB0..0xC0];
        let n = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let index = rec[0xC9];
        if b == 0 {
            if index as usize != count % 256 {
                return Err(SkeletonError::Count {
                    said: index,
                    found: count,
                });
            }
        } else if index as usize != b {
            return Err(SkeletonError::Index { bone: b, index });
        }
        let parent = u32_at(data, r + 0xC4)?;
        if parent as usize >= count {
            return Err(SkeletonError::Parent {
                bone: b,
                parent,
                count,
            });
        }
        let (follows, follows_too) = (rec[0xCE], rec[0xCF]);
        if follows.max(follows_too) as usize >= count {
            return Err(SkeletonError::Follows {
                bone: b,
                follows: follows.max(follows_too),
                count,
            });
        }
        let mut sphere = [0.0; 4];
        for (k, v) in sphere.iter_mut().enumerate() {
            *v = f32::from_bits(u32_at(data, r + 0xA0 + k * 4)?);
        }
        bones.push(Bone {
            name: String::from_utf8_lossy(&name[..n]).into_owned(),
            bind: mat4(data, r)?,
            inverse_bind: mat4(data, r + 0x40)?,
            first_child: u32_at(data, r + 0x80)?,
            parent,
            group: rec[0xC8],
            percent: [rec[0xCB], rec[0xCC], rec[0xCD]],
            per_axis: rec[0xCA] != 0,
            follows,
            follows_too,
            sphere,
            unknown_84: u32_at(data, r + 0x84)?,
            unknown_8a: u16::from_le_bytes([rec[0x8A], rec[0x8B]]),
            unknown_c0: u32_at(data, r + 0xC0)?,
        });
    }
    Ok(Some(bones))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bone(name: &str, index: u8, parent: u32, t: [f32; 3]) -> Vec<u8> {
        let mut r = vec![0u8; BONE_SIZE];
        let put = |r: &mut Vec<u8>, o: usize, v: f32| r[o..o + 4].copy_from_slice(&v.to_le_bytes());
        for i in 0..4 {
            put(&mut r, (i * 4 + i) * 4, 1.0);
            put(&mut r, 0x40 + (i * 4 + i) * 4, 1.0);
        }
        for k in 0..3 {
            put(&mut r, (12 + k) * 4, t[k]);
            put(&mut r, 0x40 + (12 + k) * 4, -t[k]);
        }
        r[0xB0..0xB0 + name.len()].copy_from_slice(name.as_bytes());
        r[0xC4..0xC8].copy_from_slice(&parent.to_le_bytes());
        r[0xC9] = index;
        r
    }

    /// A chunk with one empty-ish model of `size` bytes, then the given tail.
    fn chunk(tail: &[u8]) -> Vec<u8> {
        let model_at = 8usize;
        let size = 0x90usize;
        let mut d = vec![0u8; model_at + size];
        d[0..2].copy_from_slice(&1u16.to_le_bytes());
        d[4..8].copy_from_slice(&(model_at as u32).to_le_bytes());
        d[model_at + 0x84..model_at + 0x88].copy_from_slice(&(size as u32).to_le_bytes());
        d.extend(tail);
        d
    }

    #[test]
    fn parses_hierarchy_and_bind_positions() {
        let mut tail = bone("main", 3, 0, [0.0, 0.0, 0.0]);
        tail.extend(bone("body", 1, 0, [0.0, 1.0, 0.0]));
        tail.extend(bone("head", 2, 1, [0.0, 1.5, 0.1]));
        tail.extend([0xEE; 16]);
        let bones = parse_skeleton(&chunk(&tail)).unwrap().unwrap();
        assert_eq!(bones.len(), 3);
        assert_eq!(bones[2].name, "head");
        assert_eq!(bones[2].parent, 1);
        assert_eq!(bones[2].position(), [0.0, 1.5, 0.1]);
    }

    #[test]
    fn no_tail_means_no_skeleton() {
        let mut c = chunk(&[]);
        c.extend([0xEE; 6]);
        assert!(parse_skeleton(&c).unwrap().is_none());
    }

    #[test]
    fn rejects_wrong_root_count() {
        let mut tail = bone("main", 5, 0, [0.0; 3]);
        tail.extend(bone("body", 1, 0, [0.0; 3]));
        assert!(matches!(
            parse_skeleton(&chunk(&tail)),
            Err(SkeletonError::Count { said: 5, found: 2 })
        ));
    }

    #[test]
    fn rejects_bad_parent() {
        let mut tail = bone("main", 2, 0, [0.0; 3]);
        tail.extend(bone("body", 1, 7, [0.0; 3]));
        assert!(matches!(
            parse_skeleton(&chunk(&tail)),
            Err(SkeletonError::Parent { parent: 7, .. })
        ));
    }
}
