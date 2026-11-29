//! Materials (`.dbl` chunk `0x67`) and per-model texture lists (chunk `0x29`).
//!
//! Both chunks start with `u16 count, u16 1, u32 offset[count]` (offsets from chunk start).
//!
//! ```text
//! Material (0x67 record)
//!   0x00 u32 0xFFFFFFFF
//!   0x04 u32 layer_count          0 (the "no material" record at index 0), 1 or 2
//!   0x08 layer_count × 44-byte layer:
//!     +0x00 u16 texture           index into the same file's texture set (chunk 0x82)
//!     +0x02 u8  0
//!     +0x03 u8  1 or 6            unknown
//!     +0x04 u8[4]                 e.g. 01 01 01 00; last byte 0/4/6 (blend mode? 6 on env maps)
//!     +0x08 u32                   colour or flags, e.g. 0x00D3F6D2 / 0x0118F6D2
//!     +0x0C char[32] name         Maya file node, e.g. "SF_HallPass_file1"
//!
//! Model texture list (0x29 record), one per model in the mesh chunk:
//!   u32 count, u32 texture[count]       textures used by the model's materials (all layers),
//!                                       probably so they can be loaded/bound up front
//! ```
//!
//! Meshes reference materials through their part's render groups: draw.group selects a
//! group whose u32 at +0x0C is a direct index into the `0x67` list (empty records counted).

use thiserror::Error;

const LAYER_SIZE: usize = 44;

#[derive(Debug, Error)]
pub enum MaterialError {
    #[error("read past end of chunk at {0:#x}")]
    Eof(usize),
    #[error("material {index}: header word {value:#x} (expected 0xFFFFFFFF)")]
    Header { index: usize, value: u32 },
    #[error("material {index}: {layers} layers do not fit before {end:#x}")]
    Layers {
        index: usize,
        layers: u32,
        end: usize,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub texture: u16,
    pub flags_03: u8,
    pub flags_04: [u8; 4],
    pub color: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Material {
    pub layers: Vec<Layer>,
}

impl Material {
    /// The texture drawn as the base colour, if any.
    pub fn base_texture(&self) -> Option<u16> {
        self.layers.first().map(|l| l.texture)
    }
}

fn get<'a>(d: &'a [u8], o: usize, n: usize) -> Result<&'a [u8], MaterialError> {
    d.get(o..o.checked_add(n).ok_or(MaterialError::Eof(o))?)
        .ok_or(MaterialError::Eof(o))
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, MaterialError> {
    Ok(u32::from_le_bytes(get(d, o, 4)?.try_into().unwrap()))
}

/// Returns the record offsets of a `count + offset table` chunk, plus a final end offset.
fn table(d: &[u8]) -> Result<Vec<usize>, MaterialError> {
    let count = u16::from_le_bytes(get(d, 0, 2)?.try_into().unwrap()) as usize;
    let mut offs = (0..count)
        .map(|i| u32_at(d, 4 + i * 4).map(|o| o as usize))
        .collect::<Result<Vec<_>, _>>()?;
    offs.push(d.len());
    Ok(offs)
}

/// Parses a `0x67` chunk.
pub fn parse_materials(data: &[u8]) -> Result<Vec<Material>, MaterialError> {
    let offs = table(data)?;
    let mut out = Vec::with_capacity(offs.len() - 1);
    for index in 0..offs.len() - 1 {
        let (o, end) = (offs[index], offs[index + 1]);
        let head = u32_at(data, o)?;
        if head != u32::MAX {
            return Err(MaterialError::Header { index, value: head });
        }
        let layers = u32_at(data, o + 4)?;
        if o + 8 + layers as usize * LAYER_SIZE > end {
            return Err(MaterialError::Layers { index, layers, end });
        }
        let mut mat = Material::default();
        for k in 0..layers as usize {
            let l = get(data, o + 8 + k * LAYER_SIZE, LAYER_SIZE)?;
            let name = &l[12..44];
            let n = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            mat.layers.push(Layer {
                texture: u16::from_le_bytes([l[0], l[1]]),
                flags_03: l[3],
                flags_04: [l[4], l[5], l[6], l[7]],
                color: u32::from_le_bytes(l[8..12].try_into().unwrap()),
                name: String::from_utf8_lossy(&name[..n]).into_owned(),
            });
        }
        out.push(mat);
    }
    Ok(out)
}

/// Parses a `0x29` chunk: for each model, the texture indices its materials use.
pub fn parse_model_texture_lists(data: &[u8]) -> Result<Vec<Vec<u32>>, MaterialError> {
    let offs = table(data)?;
    (0..offs.len() - 1)
        .map(|i| {
            let o = offs[i];
            let n = u32_at(data, o)? as usize;
            (0..n).map(|k| u32_at(data, o + 4 + k * 4)).collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(tex: u16, name: &str) -> Vec<u8> {
        let mut l = vec![0u8; LAYER_SIZE];
        l[0..2].copy_from_slice(&tex.to_le_bytes());
        l[3] = 1;
        l[4..8].copy_from_slice(&[1, 1, 1, 0]);
        l[8..12].copy_from_slice(&0x00D3_F6D2u32.to_le_bytes());
        l[12..12 + name.len()].copy_from_slice(name.as_bytes());
        l
    }

    fn chunk(records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![0u8; 4 + 4 * records.len()];
        out[0..2].copy_from_slice(&(records.len() as u16).to_le_bytes());
        out[2..4].copy_from_slice(&1u16.to_le_bytes());
        for (i, r) in records.iter().enumerate() {
            let at = out.len() as u32;
            out[4 + i * 4..8 + i * 4].copy_from_slice(&at.to_le_bytes());
            out.extend(r);
        }
        out
    }

    fn material(layers: &[Vec<u8>]) -> Vec<u8> {
        let mut r = u32::MAX.to_le_bytes().to_vec();
        r.extend((layers.len() as u32).to_le_bytes());
        for l in layers {
            r.extend(l);
        }
        r
    }

    #[test]
    fn parses_null_single_and_double_layer() {
        let c = chunk(&[
            material(&[]),
            material(&[layer(0, "SF_HallPass_file1")]),
            material(&[layer(0, "base"), layer(1, "env")]),
        ]);
        let m = parse_materials(&c).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0].base_texture(), None);
        assert_eq!(m[1].layers[0].name, "SF_HallPass_file1");
        assert_eq!(m[1].layers[0].color, 0x00D3_F6D2);
        assert_eq!(m[2].layers[1].texture, 1);
    }

    #[test]
    fn rejects_bad_header() {
        let mut rec = material(&[layer(0, "x")]);
        rec[0] = 0;
        assert!(matches!(
            parse_materials(&chunk(&[rec])),
            Err(MaterialError::Header { .. })
        ));
    }

    #[test]
    fn parses_model_lists() {
        let mut a = 1u32.to_le_bytes().to_vec();
        a.extend(0u32.to_le_bytes());
        let mut b = 2u32.to_le_bytes().to_vec();
        b.extend(0xDu32.to_le_bytes());
        b.extend(0xEu32.to_le_bytes());
        assert_eq!(
            parse_model_texture_lists(&chunk(&[a, b])).unwrap(),
            vec![vec![0], vec![0xD, 0xE]]
        );
    }
}
