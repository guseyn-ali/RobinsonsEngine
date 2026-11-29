//! `.hog` archives: a flat list of named files.
//!
//! Layout (all integers little-endian u32 unless noted):
//!
//! ```text
//! 0x00 u16 version (=1)   u16 unknown (=2)
//! 0x04 alignment          data blocks and the entry table start on this boundary
//! 0x08 zero
//! 0x0C hash               unknown checksum/hash
//! 0x10 file_count
//! 0x14 table_size         size of entry table + name table, in bytes
//! 0x18 hash               unknown
//! 0x1C zero
//! align_up(0x20, alignment):
//!      file_count * { name_offset, data_offset, size, hash }   (16 bytes each)
//!      NUL-terminated names, at the absolute name_offset of each entry
//! ```

use std::io::{self, Read, Seek, SeekFrom};

use thiserror::Error;

const HEADER_SIZE: u64 = 0x20;
const ENTRY_SIZE: u64 = 16;

#[derive(Debug, Error)]
pub enum HogError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
    #[error("unsupported hog version {0}")]
    Version(u16),
    #[error("invalid alignment {0:#x}")]
    Alignment(u32),
    #[error("entry {index} is out of bounds (offset {offset:#x}, size {size:#x}, file size {file_size:#x})")]
    OutOfBounds {
        index: usize,
        offset: u32,
        size: u32,
        file_size: u64,
    },
    #[error("name for entry {0} is not terminated")]
    BadName(usize),
}

#[derive(Debug, Clone)]
pub struct HogEntry {
    pub name: String,
    pub offset: u32,
    pub size: u32,
    pub hash: u32,
}

#[derive(Debug, Clone)]
pub struct HogHeader {
    pub version: u16,
    pub unknown_02: u16,
    pub alignment: u32,
    pub hash_0c: u32,
    pub table_size: u32,
    pub hash_18: u32,
}

/// An opened archive. Entry data is read lazily from the underlying reader.
pub struct Hog<R> {
    reader: R,
    pub header: HogHeader,
    pub entries: Vec<HogEntry>,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn align_up(v: u64, a: u64) -> u64 {
    v.div_ceil(a) * a
}

impl<R: Read + Seek> Hog<R> {
    pub fn open(mut reader: R) -> Result<Self, HogError> {
        let file_size = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;

        let mut h = [0u8; HEADER_SIZE as usize];
        reader.read_exact(&mut h)?;
        let header = HogHeader {
            version: u16_at(&h, 0x00),
            unknown_02: u16_at(&h, 0x02),
            alignment: u32_at(&h, 0x04),
            hash_0c: u32_at(&h, 0x0C),
            table_size: u32_at(&h, 0x14),
            hash_18: u32_at(&h, 0x18),
        };
        let count = u32_at(&h, 0x10) as usize;

        if header.version != 1 {
            return Err(HogError::Version(header.version));
        }
        if header.alignment == 0 || !header.alignment.is_power_of_two() {
            return Err(HogError::Alignment(header.alignment));
        }

        let table_start = align_up(HEADER_SIZE, header.alignment as u64);
        let table_len = header.table_size as u64;
        if table_start + table_len > file_size || (count as u64) * ENTRY_SIZE > table_len {
            return Err(HogError::OutOfBounds {
                index: 0,
                offset: table_start as u32,
                size: header.table_size,
                file_size,
            });
        }

        reader.seek(SeekFrom::Start(table_start))?;
        let mut table = vec![0u8; table_len as usize];
        reader.read_exact(&mut table)?;

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let e = i * ENTRY_SIZE as usize;
            let name_off = u32_at(&table, e) as u64;
            let offset = u32_at(&table, e + 4);
            let size = u32_at(&table, e + 8);
            let hash = u32_at(&table, e + 12);

            if offset as u64 + size as u64 > file_size {
                return Err(HogError::OutOfBounds {
                    index: i,
                    offset,
                    size,
                    file_size,
                });
            }

            let rel = name_off
                .checked_sub(table_start)
                .filter(|r| *r < table_len)
                .ok_or(HogError::BadName(i))? as usize;
            let end = table[rel..]
                .iter()
                .position(|&c| c == 0)
                .ok_or(HogError::BadName(i))?;
            let name = String::from_utf8_lossy(&table[rel..rel + end]).into_owned();

            entries.push(HogEntry {
                name,
                offset,
                size,
                hash,
            });
        }

        Ok(Self {
            reader,
            header,
            entries,
        })
    }

    pub fn find(&self, name: &str) -> Option<&HogEntry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }

    pub fn read(&mut self, entry: &HogEntry) -> Result<Vec<u8>, HogError> {
        self.reader.seek(SeekFrom::Start(entry.offset as u64))?;
        let mut buf = vec![0u8; entry.size as usize];
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Builds a tiny archive in the shipped layout.
    fn build(alignment: u32, files: &[(&str, &[u8])]) -> Vec<u8> {
        let a = alignment as usize;
        let table_start = 0x20usize.div_ceil(a) * a;
        let names_start = table_start + files.len() * 16;
        let mut names = Vec::new();
        let mut name_offs = Vec::new();
        for (n, _) in files {
            name_offs.push(names_start + names.len());
            names.extend_from_slice(n.as_bytes());
            names.push(0);
        }
        let table_size = files.len() * 16 + names.len();
        let mut data_off = (table_start + table_size).div_ceil(a) * a;

        let mut out = vec![0u8; table_start];
        out[0..2].copy_from_slice(&1u16.to_le_bytes());
        out[2..4].copy_from_slice(&2u16.to_le_bytes());
        out[4..8].copy_from_slice(&alignment.to_le_bytes());
        out[0x10..0x14].copy_from_slice(&(files.len() as u32).to_le_bytes());
        out[0x14..0x18].copy_from_slice(&(table_size as u32).to_le_bytes());

        let mut offsets = Vec::new();
        for (_, d) in files {
            offsets.push(data_off);
            data_off = (data_off + d.len()).div_ceil(a) * a;
        }
        for (i, (_, d)) in files.iter().enumerate() {
            for v in [name_offs[i], offsets[i], d.len(), 0] {
                out.extend_from_slice(&(v as u32).to_le_bytes());
            }
        }
        out.extend_from_slice(&names);
        for (i, (_, d)) in files.iter().enumerate() {
            out.resize(offsets[i], 0);
            out.extend_from_slice(d);
        }
        out
    }

    #[test]
    fn reads_entries_and_data() {
        for align in [0x20, 0x800] {
            let bytes = build(align, &[("A.TXT", b"hello"), ("B/C.OGG", b"OggS...")]);
            let mut hog = Hog::open(Cursor::new(bytes)).unwrap();
            assert_eq!(hog.entries.len(), 2);
            assert_eq!(hog.entries[1].name, "B/C.OGG");
            let e = hog.find("a.txt").unwrap().clone();
            assert_eq!(hog.read(&e).unwrap(), b"hello");
        }
    }

    #[test]
    fn rejects_bad_version() {
        let mut bytes = build(0x20, &[("A", b"x")]);
        bytes[0] = 9;
        assert!(matches!(
            Hog::open(Cursor::new(bytes)),
            Err(HogError::Version(9))
        ));
    }
}
