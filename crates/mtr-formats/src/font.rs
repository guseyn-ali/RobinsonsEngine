//! Bitmap fonts: `data_dx/fonts/*.fnt` (`fnt2`), with the glyph atlas in the `.DBL` of the
//! same name and controller-button glyphs in `fonts/CtrlBtns.DBL`.
//!
//! All values little-endian. "fx" = 16.16 fixed point.
//!
//! ```text
//! header (0x44 bytes)
//! 0x00 [u8;4] "fnt2"
//! 0x04 u32 version (1)
//! 0x08 u32 file size
//! 0x0C u32 = property list offset (end of the tables)
//! 0x10 u32 metrics offset (0x44): 5 × fx; [0] = line height
//! 0x14 u32 strings offset, 0x18 u32 count      NUL-terminated, see `FontStrings`
//! 0x1C u32 block offset,   0x20 u32 count      u32 each, meaning unknown
//! 0x24 u32 map offset,     0x28 u32 count      i16 per character, from U+000E
//! 0x2C u32 glyph offset,   0x30 u32 count      44 bytes each
//! 0x34 u32 special offset, 0x38 u32 count      12 bytes each
//! 0x3C u32 property offset, 0x40 u32 count     tagged records to end of file
//! ```
//!
//! **Char map:** entry `i` is character `0x0E + i` (Latin-1 order). `v > 0` → glyph `v - 1`,
//! `v == 0` → no glyph, `v < 0` → special `-v - 1` (a button picture).
//!
//! **Glyph** (44 bytes): `i32 x0, y0, x1, y1` atlas pixel rectangle; then fx
//! `a, top, b, line_height, c`; then two u32 that are 0 in every font. `a`/`b`/`c` are
//! Windows-style ABC widths: left bearing, ink width, right bearing; the pen advances
//! `a + b + c`. The atlas cell is wider than `b` by the outline/padding around the ink.
//! `top` is the cell's top below the line top.
//!
//! **Special** (12 bytes): `u32 char`, `u32 texture index in CtrlBtns.DBL`, fx scale.
//!
//! **Property** record: `u16 size` (bytes, including this 4-byte head), `u16 id`, then
//! `(size - 4) / 4` u32 values. The ids look like the font tool's settings; id 19 repeats the
//! specials.

use thiserror::Error;

pub const MAGIC: &[u8; 4] = b"fnt2";
/// The character of char-map entry 0.
pub const FIRST_CHAR: u32 = 0x0E;
const HEADER_LEN: usize = 0x44;
pub const GLYPH_LEN: usize = 44;
pub const SPECIAL_LEN: usize = 12;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FontError {
    #[error("not an fnt2 file")]
    BadMagic,
    #[error("truncated at 0x{0:x}")]
    Truncated(usize),
    #[error("section at 0x{off:x} × {count} runs past the end of the file")]
    BadSection { off: usize, count: usize },
    #[error("property record at 0x{0:x} has size {1}")]
    BadProperty(usize, u16),
    #[error("string table is not NUL-terminated")]
    BadStrings,
}

fn fx(v: u32) -> f32 {
    v as i32 as f32 / 65536.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    /// Atlas rectangle in pixels: x0, y0, x1, y1 (exclusive end).
    pub rect: [i32; 4],
    pub a: f32,
    pub top: f32,
    pub b: f32,
    pub line_height: f32,
    pub c: f32,
    /// Always 0 in the shipped fonts.
    pub unk: [u32; 2],
}

impl Glyph {
    pub fn advance(&self) -> f32 {
        self.a + self.b + self.c
    }
    pub fn width(&self) -> i32 {
        self.rect[2] - self.rect[0]
    }
    pub fn height(&self) -> i32 {
        self.rect[3] - self.rect[1]
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Special {
    pub ch: u32,
    /// Texture index in `fonts/CtrlBtns.DBL`.
    pub texture: u32,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub id: u16,
    pub values: Vec<u32>,
}

/// What a character draws as.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GlyphRef<'a> {
    Glyph(&'a Glyph),
    Special(&'a Special),
    Missing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub version: u32,
    /// fx values; `[0]` equals every glyph's `line_height`, the rest unknown.
    pub metrics: [f32; 5],
    /// In order: button atlas (`fonts/CtrlBtns.DBL`), font name, charset, style, source
    /// `.chars` path, character spec, and (in 10 of 15 fonts) the source Windows face.
    pub strings: Vec<String>,
    pub block: Vec<u32>,
    pub map: Vec<i16>,
    pub glyphs: Vec<Glyph>,
    pub specials: Vec<Special>,
    pub properties: Vec<Property>,
}

struct R<'a>(&'a [u8]);

impl R<'_> {
    fn u32(&self, at: usize) -> Result<u32, FontError> {
        let b = self.0.get(at..at + 4).ok_or(FontError::Truncated(at))?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u16(&self, at: usize) -> Result<u16, FontError> {
        let b = self.0.get(at..at + 2).ok_or(FontError::Truncated(at))?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn section(&self, at: usize, size: usize) -> Result<(usize, usize), FontError> {
        let off = self.u32(at)? as usize;
        let count = self.u32(at + 4)? as usize;
        match count.checked_mul(size).and_then(|n| n.checked_add(off)) {
            Some(end) if end <= self.0.len() => Ok((off, count)),
            _ => Err(FontError::BadSection { off, count }),
        }
    }
}

impl Font {
    pub fn parse(d: &[u8]) -> Result<Self, FontError> {
        if d.get(..4) != Some(MAGIC.as_slice()) {
            return Err(FontError::BadMagic);
        }
        if d.len() < HEADER_LEN {
            return Err(FontError::Truncated(d.len()));
        }
        let r = R(d);
        let version = r.u32(0x04)?;
        let metrics_off = r.u32(0x10)? as usize;
        let mut metrics = [0f32; 5];
        for (k, m) in metrics.iter_mut().enumerate() {
            *m = fx(r.u32(metrics_off + 4 * k)?);
        }

        let (s_off, s_n) = r.section(0x14, 1)?;
        let mut strings = Vec::with_capacity(s_n);
        let mut at = s_off;
        for _ in 0..s_n {
            let tail = d.get(at..).ok_or(FontError::BadStrings)?;
            let end = tail
                .iter()
                .position(|&b| b == 0)
                .ok_or(FontError::BadStrings)?;
            strings.push(String::from_utf8_lossy(&tail[..end]).into_owned());
            at += end + 1;
        }

        let (b_off, b_n) = r.section(0x1c, 4)?;
        let block = (0..b_n)
            .map(|k| r.u32(b_off + 4 * k))
            .collect::<Result<_, _>>()?;

        let (m_off, m_n) = r.section(0x24, 2)?;
        let map = (0..m_n)
            .map(|k| r.u16(m_off + 2 * k).map(|v| v as i16))
            .collect::<Result<_, _>>()?;

        let (g_off, g_n) = r.section(0x2c, GLYPH_LEN)?;
        let mut glyphs = Vec::with_capacity(g_n);
        for k in 0..g_n {
            let at = g_off + GLYPH_LEN * k;
            let w = |i: usize| r.u32(at + 4 * i);
            glyphs.push(Glyph {
                rect: [w(0)? as i32, w(1)? as i32, w(2)? as i32, w(3)? as i32],
                a: fx(w(4)?),
                top: fx(w(5)?),
                b: fx(w(6)?),
                line_height: fx(w(7)?),
                c: fx(w(8)?),
                unk: [w(9)?, w(10)?],
            });
        }

        let (x_off, x_n) = r.section(0x34, SPECIAL_LEN)?;
        let mut specials = Vec::with_capacity(x_n);
        for k in 0..x_n {
            let at = x_off + SPECIAL_LEN * k;
            specials.push(Special {
                ch: r.u32(at)?,
                texture: r.u32(at + 4)?,
                scale: fx(r.u32(at + 8)?),
            });
        }

        let p_off = r.u32(0x3c)? as usize;
        let p_n = r.u32(0x40)? as usize;
        let mut properties = Vec::with_capacity(p_n.min(256));
        let mut at = p_off;
        for _ in 0..p_n {
            let size = r.u16(at)?;
            let id = r.u16(at + 2)?;
            if size < 4 || size % 4 != 0 || at + size as usize > d.len() {
                return Err(FontError::BadProperty(at, size));
            }
            let values = (0..(size as usize - 4) / 4)
                .map(|k| r.u32(at + 4 + 4 * k))
                .collect::<Result<_, _>>()?;
            properties.push(Property { id, values });
            at += size as usize;
        }

        Ok(Font {
            version,
            metrics,
            strings,
            block,
            map,
            glyphs,
            specials,
            properties,
        })
    }

    pub fn line_height(&self) -> f32 {
        self.metrics[0]
    }

    /// Raw char-map value for a character, if it is in the map.
    pub fn map_value(&self, ch: char) -> Option<i16> {
        let i = (ch as u32).checked_sub(FIRST_CHAR)? as usize;
        self.map.get(i).copied()
    }

    /// What `ch` draws as. Characters outside the map are missing.
    pub fn lookup(&self, ch: char) -> GlyphRef<'_> {
        match self.map_value(ch) {
            Some(v) if v > 0 => self
                .glyphs
                .get(v as usize - 1)
                .map_or(GlyphRef::Missing, GlyphRef::Glyph),
            Some(v) if v < 0 => self
                .specials
                .get((-(v as i32) - 1) as usize)
                .map_or(GlyphRef::Missing, GlyphRef::Special),
            _ => GlyphRef::Missing,
        }
    }

    /// First value of property `id`.
    pub fn property(&self, id: u16) -> Option<u32> {
        self.properties
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| p.values.first().copied())
    }
}

/// Characters the shipped English fonts have no glyph for, mapped to ones they have. The
/// fonts stop at Latin-1, so typographic quotes and the ellipsis in the text need this.
/// (Our choice; how the game handles them is unknown.)
pub fn fallback(ch: char) -> Option<&'static str> {
    Some(match ch {
        '\u{2018}' | '\u{2019}' => "'",
        '\u{201C}' | '\u{201D}' => "\"",
        '\u{2026}' => "...",
        '\u{2013}' | '\u{2014}' => "-",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &mut Vec<u8>, v: u32) {
        d.extend_from_slice(&v.to_le_bytes());
    }

    /// A font with glyphs for 'A' (map value 1) and a button special at U+0010.
    fn sample() -> Vec<u8> {
        let metrics_off = HEADER_LEN;
        let s_off = metrics_off + 20;
        let strings = b"fonts/CtrlBtns.DBL\0Test\0";
        let b_off = s_off + strings.len();
        let m_off = b_off + 4;
        let map_n = ('B' as u32 - FIRST_CHAR) as usize;
        let g_off = m_off + 2 * map_n;
        let x_off = g_off + GLYPH_LEN;
        let p_off = x_off + SPECIAL_LEN;
        let mut d = Vec::new();
        d.extend_from_slice(MAGIC);
        for v in [
            1,
            0,
            p_off as u32,
            metrics_off as u32,
            s_off as u32,
            2,
            b_off as u32,
            1,
        ] {
            put(&mut d, v);
        }
        for v in [
            m_off as u32,
            map_n as u32,
            g_off as u32,
            1,
            x_off as u32,
            1,
            p_off as u32,
            1,
        ] {
            put(&mut d, v);
        }
        assert_eq!(d.len(), HEADER_LEN);
        for v in [20 << 16, 0, 0, 0, 0] {
            put(&mut d, v);
        }
        d.extend_from_slice(strings);
        put(&mut d, 0x00ff_ffff);
        for i in 0..map_n {
            let ch = FIRST_CHAR + i as u32;
            let v: i16 = match ch {
                0x41 => 1,
                0x10 => -1,
                _ => 0,
            };
            d.extend_from_slice(&v.to_le_bytes());
        }
        for v in [
            2,
            3,
            14,
            23,
            1 << 16,
            4 << 16,
            10 << 16,
            20 << 16,
            1 << 15,
            0,
            0,
        ] {
            put(&mut d, v);
        }
        for v in [0x10, 5, 1 << 16] {
            put(&mut d, v);
        }
        d.extend_from_slice(&12u16.to_le_bytes());
        d.extend_from_slice(&7u16.to_le_bytes());
        put(&mut d, 256);
        put(&mut d, 128);
        let n = d.len() as u32;
        d[8..12].copy_from_slice(&n.to_le_bytes());
        d
    }

    #[test]
    fn parses_sections() {
        let f = Font::parse(&sample()).unwrap();
        assert_eq!(f.version, 1);
        assert_eq!(f.line_height(), 20.0);
        assert_eq!(f.strings, vec!["fonts/CtrlBtns.DBL", "Test"]);
        assert_eq!(f.block, vec![0x00ff_ffff]);
        let GlyphRef::Glyph(g) = f.lookup('A') else {
            panic!("no glyph for A")
        };
        assert_eq!(g.rect, [2, 3, 14, 23]);
        assert_eq!((g.width(), g.height()), (12, 20));
        assert_eq!(g.advance(), 11.5);
        assert_eq!(g.top, 4.0);
        assert_eq!(
            f.lookup('\u{10}'),
            GlyphRef::Special(&Special {
                ch: 0x10,
                texture: 5,
                scale: 1.0
            })
        );
        assert_eq!(f.lookup('@'), GlyphRef::Missing);
        assert_eq!(f.lookup('z'), GlyphRef::Missing);
        assert_eq!(f.lookup('\u{1}'), GlyphRef::Missing);
        assert_eq!(f.property(7), Some(256));
        assert_eq!(f.properties[0].values, vec![256, 128]);
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(Font::parse(b"fnt1").unwrap_err(), FontError::BadMagic);
        let mut d = sample();
        d[0x30..0x34].copy_from_slice(&1000u32.to_le_bytes()); // glyph count
        assert!(matches!(Font::parse(&d), Err(FontError::BadSection { .. })));
        let mut d = sample();
        let n = d.len();
        d[n - 12..n - 10].copy_from_slice(&2u16.to_le_bytes()); // property size < 4
        assert!(matches!(Font::parse(&d), Err(FontError::BadProperty(..))));
    }

    #[test]
    fn fallbacks() {
        assert_eq!(fallback('\u{2019}'), Some("'"));
        assert_eq!(fallback('a'), None);
    }
}
