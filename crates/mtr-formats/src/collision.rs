//! Level collision: `.dbl` chunk `0x280` (levels only).
//!
//! ```text
//! 0x00 u32 object_size[32]        bytes per object; unused slots are 0
//! 0x80 the objects, back to back (object k starts at 0x80 + sum of earlier sizes)
//!
//! Object
//!   0x00 u32 flags                0x10000 in every shipped object
//!   0x04 f32[3] bbox_min, 0x10 f32[3] bbox_max     level space
//!   0x1C f32[4] sphere            centre and radius
//!   0x2C u32 0
//!   0x30 u32 triangle_count
//!   0x34 u32 unknown_34           3–6; probably the depth of the object's spatial tree
//!   0x44 triangle_count × Triangle (56 bytes)
//!   then the object's spatial tree (octree-like nodes with child-mask bytes 0x80, 0x40, …;
//!   not decoded: collision queries can build their own acceleration structure)
//!
//! Triangle (56 bytes)
//!   0x00 u32 tag                  packed bitfield:
//!                                   bits 24..31: dominant normal axis/sign (0=+Z, 1=+Y, 2=+X,
//!                                                4=-Z, 5=-Y, 6=-X; 142,858/142,858 verified)
//!                                   bits 16..23: `SurfType.tbl` surface type index (0..50 seen)
//!                                   bits  0..15: RGB565 debug colour (0xFFFF, 0x7BEF, 0xF81F, …)
//!   0x04 f32[3] normal            unit length
//!   0x10 f32[3] × 3 vertices      level space
//!   0x34 u32 unknown_34           usually 0
//! ```
//!
//! In `a1_egypt`, object 0 is the level itself (7,040 triangles) and the other 31 are small
//! separate pieces (2–579 triangles).

use thiserror::Error;

pub const SLOTS: usize = 32;
pub const HEADER_SIZE: usize = SLOTS * 4;
pub const DESCRIPTOR_SIZE: usize = 0x44;
pub const TRIANGLE_SIZE: usize = 0x38;

#[derive(Debug, Error)]
pub enum CollisionError {
    #[error("read past end of chunk at {0:#x}")]
    Eof(usize),
    #[error("object {index} at {offset:#x}: {count} triangles do not fit in {size:#x} bytes")]
    Overflow {
        index: usize,
        offset: usize,
        count: u32,
        size: u32,
    },
    #[error("objects end at {end:#x} but the chunk is {len:#x} bytes")]
    Length { end: usize, len: usize },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Triangle {
    pub tag: u32,
    pub normal: [f32; 3],
    pub vertices: [[f32; 3]; 3],
    pub unknown_34: u32,
}

impl Triangle {
    /// Dominant normal axis/sign bucket (the tag's high byte: 0=+Z, 1=+Y, 2=+X, 4=-Z, 5=-Y, 6=-X).
    pub fn surface(&self) -> u8 {
        (self.tag >> 24) as u8
    }

    /// `SurfType.tbl` surface type index (bits 16..23 of `tag`).
    pub fn surface_type(&self) -> u8 {
        ((self.tag >> 16) & 0xFF) as u8
    }

    /// RGB565 debug colour stored in the low 16 bits of `tag`.
    pub fn color_rgb565(&self) -> u16 {
        (self.tag & 0xFFFF) as u16
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CollisionObject {
    /// Slot in the header table (0–31).
    pub slot: usize,
    pub flags: u32,
    pub bbox_min: [f32; 3],
    pub bbox_max: [f32; 3],
    pub sphere: [f32; 4],
    pub unknown_34: u32,
    pub triangles: Vec<Triangle>,
}

fn get(d: &[u8], o: usize, n: usize) -> Result<&[u8], CollisionError> {
    d.get(o..o.checked_add(n).ok_or(CollisionError::Eof(o))?)
        .ok_or(CollisionError::Eof(o))
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, CollisionError> {
    Ok(u32::from_le_bytes(get(d, o, 4)?.try_into().unwrap()))
}

fn f32s<const N: usize>(d: &[u8], o: usize) -> Result<[f32; N], CollisionError> {
    let mut out = [0.0; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = f32::from_bits(u32_at(d, o + i * 4)?);
    }
    Ok(out)
}

/// Parses a `0x280` chunk into its collision objects (unused slots are skipped).
pub fn parse_collision(data: &[u8]) -> Result<Vec<CollisionObject>, CollisionError> {
    let mut objects = Vec::new();
    let mut at = HEADER_SIZE;
    for slot in 0..SLOTS {
        let size = u32_at(data, slot * 4)?;
        if size == 0 {
            continue;
        }
        let count = u32_at(data, at + 0x30)?;
        let needed = DESCRIPTOR_SIZE as u64 + count as u64 * TRIANGLE_SIZE as u64;
        if needed > size as u64 {
            return Err(CollisionError::Overflow {
                index: slot,
                offset: at,
                count,
                size,
            });
        }
        let mut triangles = Vec::with_capacity(count as usize);
        for t in 0..count as usize {
            let o = at + DESCRIPTOR_SIZE + t * TRIANGLE_SIZE;
            let v: [f32; 9] = f32s(data, o + 0x10)?;
            triangles.push(Triangle {
                tag: u32_at(data, o)?,
                normal: f32s(data, o + 4)?,
                vertices: [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]],
                unknown_34: u32_at(data, o + 0x34)?,
            });
        }
        let bbox: [f32; 6] = f32s(data, at + 4)?;
        objects.push(CollisionObject {
            slot,
            flags: u32_at(data, at)?,
            bbox_min: [bbox[0], bbox[1], bbox[2]],
            bbox_max: [bbox[3], bbox[4], bbox[5]],
            sphere: f32s(data, at + 0x1C)?,
            unknown_34: u32_at(data, at + 0x34)?,
            triangles,
        });
        at += size as usize;
    }
    if at != data.len() {
        return Err(CollisionError::Length {
            end: at,
            len: data.len(),
        });
    }
    Ok(objects)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(tris: &[[[f32; 3]; 3]], tree_bytes: usize) -> Vec<u8> {
        let mut o = vec![0u8; DESCRIPTOR_SIZE];
        o[0..4].copy_from_slice(&0x10000u32.to_le_bytes());
        o[0x30..0x34].copy_from_slice(&(tris.len() as u32).to_le_bytes());
        o[0x34..0x38].copy_from_slice(&5u32.to_le_bytes());
        for t in tris {
            let mut r = vec![0u8; TRIANGLE_SIZE];
            r[0..4].copy_from_slice(&0x0407_9CF4u32.to_le_bytes());
            r[8..12].copy_from_slice(&1.0f32.to_le_bytes()); // normal +Y
            for (k, v) in t.iter().flatten().enumerate() {
                r[0x10 + k * 4..0x14 + k * 4].copy_from_slice(&v.to_le_bytes());
            }
            o.extend(r);
        }
        o.extend(vec![0xAB; tree_bytes]);
        o
    }

    fn chunk(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut d = vec![0u8; HEADER_SIZE];
        for (i, o) in objects.iter().enumerate() {
            d[i * 4..i * 4 + 4].copy_from_slice(&(o.len() as u32).to_le_bytes());
        }
        for o in objects {
            d.extend(o);
        }
        d
    }

    #[test]
    fn parses_objects_and_triangles() {
        let floor = [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]];
        let c = chunk(&[object(&[floor, floor], 64), object(&[floor], 8)]);
        let objs = parse_collision(&c).unwrap();
        assert_eq!(objs.len(), 2);
        assert_eq!(objs[0].triangles.len(), 2);
        assert_eq!(objs[1].slot, 1);
        let t = &objs[0].triangles[0];
        assert_eq!(t.normal, [0.0, 1.0, 0.0]);
        assert_eq!(t.vertices[2], [1.0, 0.0, 0.0]);
        assert_eq!(t.surface(), 4);
    }

    #[test]
    fn rejects_triangles_that_overflow_the_object() {
        let mut c = chunk(&[object(&[[[0.0; 3]; 3]], 0)]);
        c[HEADER_SIZE + 0x30] = 9; // claims 9 triangles in room for 1
        assert!(matches!(
            parse_collision(&c),
            Err(CollisionError::Overflow { count: 9, .. })
        ));
    }

    #[test]
    fn rejects_size_table_that_misses_the_end() {
        let mut c = chunk(&[object(&[], 0)]);
        c.push(0);
        assert!(matches!(
            parse_collision(&c),
            Err(CollisionError::Length { .. })
        ));
    }
}
