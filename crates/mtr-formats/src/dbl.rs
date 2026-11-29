//! `.dbl` bundles: a sequence of typed chunks.
//!
//! Layout (little-endian):
//!
//! ```text
//! File header, 0x20 bytes
//!   0x00 u32  0x30            (constant; meaning unknown)
//!   0x04 u32  0
//!   0x08 [u8;2] platform tag  "DX" (PC assets) or "DB"
//!   0x0A ..   zero
//!   0x10 u32  0x100           (format version?)
//!   0x14 u32  0
//!   0x18 u32  chunk_count
//!   0x1C u32  max_chunk_size  largest data_size of any chunk (load-buffer size)
//!
//! chunk_count × chunk:
//!   0x00 u16  kind            chunk type id
//!   0x02 u16  version         0x0E in every shipped file
//!   0x04 u32  data_size       bytes of data following the 0x40-byte header
//!   0x08 u16  flags           unknown (1, 2, 4 seen)
//!   0x0A ..   NUL-padded ASCII tag, "1000" in every shipped file
//!   0x40 ..   data_size bytes, tail padded with 0xEE
//! ```

use thiserror::Error;

pub const FILE_HEADER_SIZE: usize = 0x20;
pub const CHUNK_HEADER_SIZE: usize = 0x40;

#[derive(Debug, Error)]
pub enum DblError {
    #[error("file too small for a dbl header ({0} bytes)")]
    TooSmall(usize),
    #[error("bad magic {0:#x} (expected 0x30)")]
    Magic(u32),
    #[error("chunk {index} at {offset:#x} runs past end of file (data_size {size:#x}, file size {file_size:#x})")]
    Truncated {
        index: usize,
        offset: usize,
        size: u32,
        file_size: usize,
    },
    #[error("{0} trailing bytes after the last chunk")]
    Trailing(usize),
}

#[derive(Debug, Clone)]
pub struct DblHeader {
    pub platform: [u8; 2],
    pub version: u32,
    pub chunk_count: u32,
    pub max_chunk_size: u32,
}

#[derive(Debug, Clone)]
pub struct Chunk<'a> {
    /// Offset of the chunk header in the file.
    pub offset: usize,
    pub kind: u16,
    pub version: u16,
    pub flags: u16,
    pub tag: String,
    pub data: &'a [u8],
}

#[derive(Debug)]
pub struct Dbl<'a> {
    pub header: DblHeader,
    pub chunks: Vec<Chunk<'a>>,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

impl<'a> Dbl<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, DblError> {
        if bytes.len() < FILE_HEADER_SIZE {
            return Err(DblError::TooSmall(bytes.len()));
        }
        let magic = u32_at(bytes, 0);
        if magic != 0x30 {
            return Err(DblError::Magic(magic));
        }
        let header = DblHeader {
            platform: [bytes[8], bytes[9]],
            version: u32_at(bytes, 0x10),
            chunk_count: u32_at(bytes, 0x18),
            max_chunk_size: u32_at(bytes, 0x1C),
        };

        let mut chunks = Vec::new();
        let mut off = FILE_HEADER_SIZE;
        for index in 0..header.chunk_count as usize {
            if off + CHUNK_HEADER_SIZE > bytes.len() {
                return Err(DblError::Truncated {
                    index,
                    offset: off,
                    size: 0,
                    file_size: bytes.len(),
                });
            }
            let h = &bytes[off..off + CHUNK_HEADER_SIZE];
            let size = u32_at(h, 4);
            let data_start = off + CHUNK_HEADER_SIZE;
            let data_end = data_start
                .checked_add(size as usize)
                .filter(|&e| e <= bytes.len())
                .ok_or(DblError::Truncated {
                    index,
                    offset: off,
                    size,
                    file_size: bytes.len(),
                })?;
            let tag_bytes = &h[0x0A..];
            let tag_len = tag_bytes
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(tag_bytes.len());
            chunks.push(Chunk {
                offset: off,
                kind: u16_at(h, 0),
                version: u16_at(h, 2),
                flags: u16_at(h, 8),
                tag: String::from_utf8_lossy(&tag_bytes[..tag_len]).into_owned(),
                data: &bytes[data_start..data_end],
            });
            off = data_end;
        }
        if off != bytes.len() {
            return Err(DblError::Trailing(bytes.len() - off));
        }
        Ok(Self { header, chunks })
    }

    pub fn platform_str(&self) -> String {
        String::from_utf8_lossy(&self.header.platform).into_owned()
    }
}

impl Chunk<'_> {
    /// Data with the trailing 0xEE padding removed. Heuristic: real data can end in 0xEE.
    pub fn trimmed(&self) -> &[u8] {
        let end = self
            .data
            .iter()
            .rposition(|&b| b != 0xEE)
            .map_or(0, |p| p + 1);
        &self.data[..end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(chunks: &[(u16, u16, &[u8])]) -> Vec<u8> {
        let mut out = vec![0u8; FILE_HEADER_SIZE];
        out[0] = 0x30;
        out[8..10].copy_from_slice(b"DX");
        out[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes());
        out[0x18..0x1C].copy_from_slice(&(chunks.len() as u32).to_le_bytes());
        let max = chunks.iter().map(|c| c.2.len()).max().unwrap_or(0) as u32;
        out[0x1C..0x20].copy_from_slice(&max.to_le_bytes());
        for (kind, flags, data) in chunks {
            let mut h = [0u8; CHUNK_HEADER_SIZE];
            h[0..2].copy_from_slice(&kind.to_le_bytes());
            h[2..4].copy_from_slice(&0x0Eu16.to_le_bytes());
            h[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
            h[8..10].copy_from_slice(&flags.to_le_bytes());
            h[0x0A..0x0E].copy_from_slice(b"1000");
            out.extend_from_slice(&h);
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn parses_chunks() {
        let bytes = build(&[
            (0x104, 1, b"whitesprite\0\xEE\xEE\xEE\xEE"),
            (0x82, 4, &[1, 2, 3]),
        ]);
        let dbl = Dbl::parse(&bytes).unwrap();
        assert_eq!(dbl.platform_str(), "DX");
        assert_eq!(dbl.chunks.len(), 2);
        assert_eq!(dbl.chunks[0].kind, 0x104);
        assert_eq!(dbl.chunks[0].tag, "1000");
        assert_eq!(dbl.chunks[0].trimmed(), b"whitesprite\0");
        assert_eq!(
            dbl.chunks[1].offset,
            FILE_HEADER_SIZE + CHUNK_HEADER_SIZE + 16
        );
        assert_eq!(dbl.chunks[1].data, &[1, 2, 3]);
    }

    #[test]
    fn rejects_truncated() {
        let mut bytes = build(&[(1, 1, &[0; 32])]);
        bytes.truncate(bytes.len() - 1);
        assert!(matches!(
            Dbl::parse(&bytes),
            Err(DblError::Truncated { index: 0, .. })
        ));
    }

    #[test]
    fn rejects_trailing() {
        let mut bytes = build(&[(1, 1, &[0; 4])]);
        bytes.push(0);
        assert!(matches!(Dbl::parse(&bytes), Err(DblError::Trailing(1))));
    }
}
