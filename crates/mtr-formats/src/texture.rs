//! Texture sets: `.dbl` chunk kind `0x82`.
//!
//! ```text
//! 0x00 u32 texture_count
//! 0x04 ..  zero, except u32 at 0x0C (=1)
//! 0x18 [u8;32] truncated source path ("e:\dev_Wilbur\Wilbur\data_dx\...")
//! 0x38 texture_count × record (0x48 bytes):
//!   +0x00 u32 format           see [`TexFormat`]
//!   +0x04 u32 0, +0x08 u32 0
//!   +0x0C u32 pixel_offset     from start of chunk data
//!   +0x10 u16 width, u16 height
//!   +0x14 u32 0, +0x18 u32 0
//!   +0x1C u32 palette_offset   palettised formats only
//!   +0x20 u16 pal_w, u16 pal_h palette entry count = pal_w * pal_h
//!   +0x24 u32 0
//!   +0x28 [u8;32] name          tail of the source .tga path
//! ```
//!
//! Colours are stored R,G,B,A with alpha in the PS2 range: 0x80 is fully opaque.

use thiserror::Error;

const RECORDS_START: usize = 0x38;
const RECORD_SIZE: usize = 0x48;

/// Low 6 bits of the raw format word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexFormat {
    /// 16-bit, 1-bit alpha: bits 0-4 R, 5-9 G, 10-14 B, 15 A.
    Rgba5551,
    /// 4-bit indices into a 16-entry palette.
    Pal4,
    /// 8-bit indices into a 256-entry palette.
    Pal8,
    /// Same bit layout as [`Self::Rgba5551`], used for cut-out textures whose
    /// alpha bit actually varies (`0x02` textures always have it set).
    Rgba5551Cutout,
    /// 32-bit RGBA.
    Rgba32,
    Unknown(u32),
}

/// Raw format bit 0x40: an animated texture (`*_atx.tga`). The record holds no
/// pixels (`pixel_offset == 0`); its frames are in a `0x87` chunk, see [`AnimatedTexture`].
pub const FLAG_ANIMATED: u32 = 0x40;
/// Raw format bit 0x4000: meaning unknown. Every case seen is 256x128.
pub const FLAG_4000: u32 = 0x4000;

impl TexFormat {
    pub fn from_raw(v: u32) -> Self {
        match v & 0x3F {
            0x02 => Self::Rgba5551,
            0x08 => Self::Pal4,
            0x09 => Self::Pal8,
            0x1A => Self::Rgba5551Cutout,
            0x1C => Self::Rgba32,
            b => Self::Unknown(b),
        }
    }

    fn bits_per_pixel(self) -> Option<usize> {
        match self {
            Self::Pal4 => Some(4),
            Self::Pal8 => Some(8),
            Self::Rgba5551 | Self::Rgba5551Cutout => Some(16),
            Self::Rgba32 => Some(32),
            Self::Unknown(_) => None,
        }
    }
}

#[derive(Debug, Error)]
pub enum TexError {
    #[error("texture set too small ({0} bytes)")]
    TooSmall(usize),
    #[error("texture {index} ({name}): {what} out of bounds")]
    OutOfBounds {
        index: usize,
        name: String,
        what: &'static str,
    },
    #[error("texture {index} ({name}): unsupported format {format:#x}")]
    Unsupported {
        index: usize,
        name: String,
        format: u32,
    },
    #[error("texture {index} ({name}): animated placeholder, decode its frames from chunk 0x87")]
    Animated { index: usize, name: String },
}

#[derive(Debug, Clone)]
pub struct TextureInfo {
    pub index: usize,
    pub name: String,
    pub format: TexFormat,
    pub raw_format: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_offset: u32,
    pub palette_offset: u32,
    pub palette_len: u32,
}

impl TextureInfo {
    /// Raw format bits above the base format (see `FLAG_*`).
    pub fn flags(&self) -> u32 {
        self.raw_format & !0x3F
    }

    pub fn is_animated(&self) -> bool {
        self.raw_format & FLAG_ANIMATED != 0
    }
}

#[derive(Debug)]
pub struct TextureSet<'a> {
    data: &'a [u8],
    pub source_path: String,
    pub textures: Vec<TextureInfo>,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// 256-colour palettes keep the PS2 GS "CSM1" order: within every block of 32
/// entries, entries 8-15 and 16-23 are swapped. Maps a pixel index to its slot.
pub fn ps2_clut_index(i: u8) -> u8 {
    (i & 0xE7) | ((i & 0x08) << 1) | ((i & 0x10) >> 1)
}

/// PS2-style alpha (0x80 = opaque) to 8-bit alpha.
fn expand_alpha(a: u8) -> u8 {
    (a as u16 * 2).min(255) as u8
}

impl<'a> TextureSet<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, TexError> {
        if data.len() < RECORDS_START {
            return Err(TexError::TooSmall(data.len()));
        }
        let count = u32_at(data, 0) as usize;
        if RECORDS_START + count * RECORD_SIZE > data.len() {
            return Err(TexError::TooSmall(data.len()));
        }
        let source_path = cstr(&data[0x18..0x38]);
        let textures = (0..count)
            .map(|index| {
                parse_record(
                    &data[RECORDS_START + index * RECORD_SIZE..][..RECORD_SIZE],
                    index,
                )
            })
            .collect();
        Ok(Self {
            data,
            source_path,
            textures,
        })
    }

    /// Byte length of the pixel data for `t`, if its format is known.
    pub fn pixel_len(t: &TextureInfo) -> Option<usize> {
        let bpp = t.format.bits_per_pixel()?;
        Some((t.width as usize * t.height as usize * bpp).div_ceil(8))
    }

    /// Decodes a texture to straight 8-bit RGBA, row-major, top row first.
    /// Animated textures have no pixels here: decode their frames from
    /// [`AnimatedTexture`] instead.
    pub fn decode_rgba(&self, t: &TextureInfo) -> Result<Vec<u8>, TexError> {
        if t.is_animated() {
            return Err(TexError::Animated {
                index: t.index,
                name: t.name.clone(),
            });
        }
        decode_pixels(self.data, t)
    }
}

/// Parses one 0x48-byte texture record.
fn parse_record(r: &[u8], index: usize) -> TextureInfo {
    let raw_format = u32_at(r, 0x00);
    TextureInfo {
        index,
        name: cstr(&r[0x28..0x48]),
        format: TexFormat::from_raw(raw_format),
        raw_format,
        width: u16_at(r, 0x10) as u32,
        height: u16_at(r, 0x12) as u32,
        pixel_offset: u32_at(r, 0x0C),
        palette_offset: u32_at(r, 0x1C),
        palette_len: u16_at(r, 0x20) as u32 * u16_at(r, 0x22) as u32,
    }
}

fn slice<'a>(
    data: &'a [u8],
    t: &TextureInfo,
    off: u32,
    len: usize,
    what: &'static str,
) -> Result<&'a [u8], TexError> {
    let start = off as usize;
    data.get(start..start.saturating_add(len))
        .ok_or_else(|| TexError::OutOfBounds {
            index: t.index,
            name: t.name.clone(),
            what,
        })
}

/// Decodes the pixels `t` describes, with offsets relative to `data`.
fn decode_pixels(data: &[u8], t: &TextureInfo) -> Result<Vec<u8>, TexError> {
    {
        let n = t.width as usize * t.height as usize;
        let Some(len) = TextureSet::pixel_len(t) else {
            return Err(TexError::Unsupported {
                index: t.index,
                name: t.name.clone(),
                format: t.raw_format,
            });
        };
        let px = slice(data, t, t.pixel_offset, len, "pixel data")?;
        let mut out = Vec::with_capacity(n * 4);

        let palette = match t.format {
            TexFormat::Pal4 | TexFormat::Pal8 => {
                let pal = slice(
                    data,
                    t,
                    t.palette_offset,
                    t.palette_len as usize * 4,
                    "palette",
                )?;
                pal.chunks_exact(4)
                    .map(|c| [c[0], c[1], c[2], expand_alpha(c[3])])
                    .collect::<Vec<_>>()
            }
            _ => Vec::new(),
        };
        let lookup = |i: usize| palette.get(i).copied().unwrap_or([255, 0, 255, 255]);

        match t.format {
            TexFormat::Pal4 => {
                for i in 0..n {
                    let b = px[i / 2];
                    let idx = if i % 2 == 0 { b & 0x0F } else { b >> 4 };
                    out.extend_from_slice(&lookup(idx as usize));
                }
            }
            TexFormat::Pal8 => {
                for &idx in px {
                    out.extend_from_slice(&lookup(ps2_clut_index(idx) as usize));
                }
            }
            TexFormat::Rgba32 => {
                for c in px.chunks_exact(4) {
                    out.extend_from_slice(&[c[0], c[1], c[2], expand_alpha(c[3])]);
                }
            }
            TexFormat::Rgba5551 | TexFormat::Rgba5551Cutout => {
                let x5 = |v: u16| ((v & 0x1F) << 3 | (v & 0x1F) >> 2) as u8;
                for c in px.chunks_exact(2) {
                    let v = u16::from_le_bytes([c[0], c[1]]);
                    let a = if v & 0x8000 != 0 { 255 } else { 0 };
                    out.extend_from_slice(&[x5(v), x5(v >> 5), x5(v >> 10), a]);
                }
            }
            TexFormat::Unknown(_) => unreachable!(),
        }
        Ok(out)
    }
}

/// Animated / swappable textures: `.dbl` chunk kind `0x87`, one per `*_atx.tga`
/// placeholder in the texture set.
///
/// ```text
/// 0x00 u32 0
/// 0x04 u16 33   u16 33       same in every shipped chunk: probably ms per frame (30 fps)
/// 0x08 u32 0
/// 0x0C u32 frame_count
/// 0x10 u32 texture           index of the placeholder in the file's texture set (0x82)
/// 0x14 u32 0
/// 0x18 frame_count × 0x48-byte texture record (same layout as in 0x82), offsets
///      relative to this chunk's data. Identical frames share pixel data, so
///      repeated records encode holds (one animation has 241 frames, 3 images).
/// ```
///
/// Some are real animations (lights, water); others hold alternate looks that the game
/// picks at runtime (e.g. outfit variants on the generic kids, Wilbur's quilt).
#[derive(Debug)]
pub struct AnimatedTexture<'a> {
    data: &'a [u8],
    pub frame_ms: u16,
    pub unknown_06: u16,
    pub texture: u32,
    pub frames: Vec<TextureInfo>,
}

const ANIM_RECORDS_START: usize = 0x18;

impl<'a> AnimatedTexture<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, TexError> {
        if data.len() < ANIM_RECORDS_START {
            return Err(TexError::TooSmall(data.len()));
        }
        let count = u32_at(data, 0x0C) as usize;
        if ANIM_RECORDS_START + count * RECORD_SIZE > data.len() {
            return Err(TexError::TooSmall(data.len()));
        }
        let frames = (0..count)
            .map(|i| {
                parse_record(
                    &data[ANIM_RECORDS_START + i * RECORD_SIZE..][..RECORD_SIZE],
                    i,
                )
            })
            .collect();
        Ok(Self {
            data,
            frame_ms: u16_at(data, 4),
            unknown_06: u16_at(data, 6),
            texture: u32_at(data, 0x10),
            frames,
        })
    }

    /// Number of distinct images (frames sharing pixel data count once).
    pub fn unique_images(&self) -> usize {
        let mut offs: Vec<_> = self.frames.iter().map(|f| f.pixel_offset).collect();
        offs.sort_unstable();
        offs.dedup();
        offs.len()
    }

    pub fn decode_frame(&self, frame: usize) -> Result<Vec<u8>, TexError> {
        let t = self
            .frames
            .get(frame)
            .ok_or(TexError::TooSmall(self.data.len()))?;
        decode_pixels(self.data, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(
        format: u32,
        px_off: u32,
        w: u16,
        h: u16,
        pal_off: u32,
        pw: u16,
        ph: u16,
        name: &str,
    ) -> Vec<u8> {
        let mut r = vec![0u8; RECORD_SIZE];
        r[0..4].copy_from_slice(&format.to_le_bytes());
        r[0x0C..0x10].copy_from_slice(&px_off.to_le_bytes());
        r[0x10..0x12].copy_from_slice(&w.to_le_bytes());
        r[0x12..0x14].copy_from_slice(&h.to_le_bytes());
        r[0x1C..0x20].copy_from_slice(&pal_off.to_le_bytes());
        r[0x20..0x22].copy_from_slice(&pw.to_le_bytes());
        r[0x22..0x24].copy_from_slice(&ph.to_le_bytes());
        r[0x28..0x28 + name.len()].copy_from_slice(name.as_bytes());
        r
    }

    #[test]
    fn decodes_pal4_and_rgba32() {
        // Header + two records, then a 16-colour palette, 2x2 4bpp pixels, 1x1 rgba pixel.
        let base = RECORDS_START + 2 * RECORD_SIZE;
        let pal_off = base as u32;
        let px4_off = pal_off + 64;
        let px32_off = px4_off + 2;

        let mut d = vec![0u8; RECORDS_START];
        d[0] = 2;
        d.extend(record(0x08, px4_off, 2, 2, pal_off, 8, 2, "a.tga"));
        d.extend(record(0x1C, px32_off, 1, 1, 0, 0, 0, "b.tga"));
        let mut pal = vec![0u8; 64];
        pal[0..4].copy_from_slice(&[255, 0, 0, 0x80]);
        pal[4..8].copy_from_slice(&[0, 255, 0, 0x40]);
        d.extend(pal);
        d.extend([0x10, 0x01]); // pixels: 0,1,1,0
        d.extend([1, 2, 3, 0x80]);

        let set = TextureSet::parse(&d).unwrap();
        assert_eq!(set.textures.len(), 2);
        assert_eq!(set.textures[0].format, TexFormat::Pal4);
        assert_eq!(set.textures[0].name, "a.tga");
        assert_eq!(set.textures[0].palette_len, 16);

        let a = set.decode_rgba(&set.textures[0]).unwrap();
        assert_eq!(&a[0..4], &[255, 0, 0, 255]);
        assert_eq!(&a[4..8], &[0, 255, 0, 128]);
        assert_eq!(&a[8..12], &[0, 255, 0, 128]);
        assert_eq!(&a[12..16], &[255, 0, 0, 255]);

        let b = set.decode_rgba(&set.textures[1]).unwrap();
        assert_eq!(b, vec![1, 2, 3, 255]);
    }

    #[test]
    fn clut_swizzle_swaps_middle_octets() {
        assert_eq!(ps2_clut_index(0), 0);
        assert_eq!(ps2_clut_index(7), 7);
        assert_eq!(ps2_clut_index(8), 16);
        assert_eq!(ps2_clut_index(16), 8);
        assert_eq!(ps2_clut_index(24), 24);
        assert_eq!(ps2_clut_index(0x28), 0x30);
        for i in 0..=255u8 {
            assert_eq!(ps2_clut_index(ps2_clut_index(i)), i);
        }
    }

    #[test]
    fn decodes_rgba5551() {
        let mut d = vec![0u8; RECORDS_START];
        d[0] = 1;
        let px_off = (RECORDS_START + RECORD_SIZE) as u32;
        d.extend(record(0x1A, px_off, 2, 1, 0, 0, 0, "c"));
        d.extend(0x801Fu16.to_le_bytes()); // opaque red
        d.extend(0x7C00u16.to_le_bytes()); // transparent blue
        let set = TextureSet::parse(&d).unwrap();
        assert_eq!(
            set.decode_rgba(&set.textures[0]).unwrap(),
            vec![255, 0, 0, 255, 0, 0, 255, 0]
        );
    }

    #[test]
    fn animated_has_no_pixels() {
        let mut d = vec![0u8; RECORDS_START];
        d[0] = 1;
        d.extend(record(0x5C, 0, 16, 16, 0, 0, 0, "glow_atx.tga"));
        let set = TextureSet::parse(&d).unwrap();
        assert!(set.textures[0].is_animated());
        assert_eq!(set.textures[0].format, TexFormat::Rgba32);
        assert!(matches!(
            set.decode_rgba(&set.textures[0]),
            Err(TexError::Animated { .. })
        ));
    }

    #[test]
    fn decodes_animated_frames_with_shared_pixels() {
        // Three frames, two images: frames 0 and 2 share pixels (a hold).
        let base = (ANIM_RECORDS_START + 3 * RECORD_SIZE) as u32;
        let mut d = vec![0u8; ANIM_RECORDS_START];
        d[4..6].copy_from_slice(&33u16.to_le_bytes());
        d[6..8].copy_from_slice(&33u16.to_le_bytes());
        d[0x0C..0x10].copy_from_slice(&3u32.to_le_bytes());
        d[0x10..0x14].copy_from_slice(&114u32.to_le_bytes());
        d.extend(record(0x1C, base, 1, 1, 0, 0, 0, "light3_atx.tga"));
        d.extend(record(0x1C, base + 4, 1, 1, 0, 0, 0, "light3_atx.tga"));
        d.extend(record(0x1C, base, 1, 1, 0, 0, 0, "light3_atx.tga"));
        d.extend([10, 20, 30, 0x80]);
        d.extend([40, 50, 60, 0x40]);

        let a = AnimatedTexture::parse(&d).unwrap();
        assert_eq!((a.frame_ms, a.texture, a.frames.len()), (33, 114, 3));
        assert_eq!(a.unique_images(), 2);
        assert_eq!(a.decode_frame(0).unwrap(), vec![10, 20, 30, 255]);
        assert_eq!(a.decode_frame(1).unwrap(), vec![40, 50, 60, 128]);
        assert_eq!(a.decode_frame(2).unwrap(), a.decode_frame(0).unwrap());
        assert!(a.decode_frame(3).is_err());
    }

    #[test]
    fn reports_out_of_bounds() {
        let mut d = vec![0u8; RECORDS_START];
        d[0] = 1;
        d.extend(record(0x1C, 0x1000, 4, 4, 0, 0, 0, "x"));
        let set = TextureSet::parse(&d).unwrap();
        assert!(matches!(
            set.decode_rgba(&set.textures[0]),
            Err(TexError::OutOfBounds { .. })
        ));
    }
}
