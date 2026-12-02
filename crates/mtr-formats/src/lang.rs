//! Localisation dictionaries: `data/lang/*.dct` (`DICT`) and `*.chars` glyph lists.
//!
//! Each language has one `<LANGUAGE>_<PLATFORM>.dct` holding every UI and subtitle string,
//! keyed by a 32-bit hash of the string ID. `StringIDs_<PLATFORM>.dct` has the same hash
//! table, but its strings are the IDs themselves (lower case, e.g. `levelname_a1_egypt`), so
//! joining the two by hash maps an ID used in the data (`LevelName_a1_egypt`) to its text.
//! The hash function itself is not known; lookups go ID → `StringIDs` → hash → text.
//!
//! Every pointer in the file is **self-relative**: the target is `field_offset + value + 1`
//! (value read as `i32`). All offsets below are from the start of the file; little-endian.
//!
//! ```text
//! 0x00  [u8;4]  "DICT"
//! 0x04  u32     0x2000 in every file (version? unknown)
//! 0x08  u32     same in every file (build tag? unknown)
//! 0x0C  u32     19 in every file (unknown)
//! 0x10  u32     slot_count: hash-table slots
//! 0x14  u32     1 in every file (unknown)
//! 0x18  ptr     -> first attribute-table descriptor
//! 0x1C  u32     attribute-table count
//! 0x20  slot_count × 12-byte slots:
//!         +0 u32 hash (0 = empty slot)
//!         +4 ptr -> NUL-terminated UTF-8 text in the string blob
//!         +8 ptr -> link record, or 0 for none
//! then  column records, 8 bytes each: ptr -> column name, u32 kind (1 = i32, 3 = string)
//! then  table descriptors, 24 bytes each:
//!         +0  ptr -> table name     +4  u32 column count
//!         +8  ptr -> first column   +12 ptr -> first row
//!         +16 u32 row size          +20 u32 row count
//! then  link records, 6 bytes each: u16 count (always 1), u16 table (always 0), u16 row
//! then  rows: row_size bytes each, one 4-byte cell per column (i32, or a string ptr)
//! then  the string blob: starts with a NUL byte, then the strings
//! ```
//!
//! A slot sits at `hash % slot_count` or after it with forward linear probing.
//!
//! In `StringIDs` the link records and rows are left out, but the pointers into the string blob
//! were not moved: they all point `links + rows` bytes too far. [`Dct::parse`] finds that
//! shift by testing which one makes every slot pointer land on the start of a string.
//!
//! Text uses UTF-8; bytes 0x0E–0x1F are glyph codes (controller buttons), which also open the
//! `.chars` lists. A `.chars` file is a UTF-16LE BOM followed by the characters a font must
//! have for that language.

use std::collections::HashMap;

use thiserror::Error;

pub const MAGIC: &[u8; 4] = b"DICT";
const HEADER_LEN: usize = 0x20;
const SLOT_LEN: usize = 12;
const COLUMN_LEN: usize = 8;
const TABLE_LEN: usize = 24;
/// Size of a link record.
pub const LINK_LEN: usize = 6;

/// Column kinds seen in the data.
pub const KIND_INT: u32 = 1;
pub const KIND_STRING: u32 = 3;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LangError {
    #[error("not a DICT file")]
    BadMagic,
    #[error("truncated at 0x{0:x}")]
    Truncated(usize),
    #[error("pointer at 0x{at:x} points outside the file (0x{target:x})")]
    BadPointer { at: usize, target: i64 },
    #[error("unterminated string at 0x{0:x}")]
    Unterminated(usize),
    #[error("string at 0x{0:x} is not UTF-8")]
    BadUtf8(usize),
    #[error("no string-blob shift makes every slot pointer land on a string")]
    NoBlobShift,
    #[error(".chars file has no UTF-16LE BOM")]
    NoBom,
    #[error(".chars file has an odd length")]
    OddLength,
    #[error(".chars file is not valid UTF-16")]
    BadUtf16,
}

/// A link from a slot to one attribute-table row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    /// Always 1 in the data. Guessed to be a row count.
    pub count: u16,
    /// Always 0 in the data. Guessed to be the table index.
    pub table: u16,
    pub row: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub hash: u32,
    pub text: String,
    /// `None` when the slot has no link, or the file has no link records (`StringIDs`).
    pub link: Option<Link>,
    /// True when the slot has a link pointer, even if the file has no link records.
    pub has_link: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub kind: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Int(i32),
    Str(String),
    /// A column kind we do not know; the raw 4 bytes.
    Raw(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    pub row_size: u32,
    pub row_count: u32,
    /// Empty when the file leaves the rows out (`StringIDs`).
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Debug, Clone)]
pub struct Dct {
    pub unk_04: u32,
    pub unk_08: u32,
    pub unk_0c: u32,
    pub unk_14: u32,
    pub slots: Vec<Option<Entry>>,
    pub tables: Vec<Table>,
    /// False when link records and rows are left out (`StringIDs`).
    pub rows_present: bool,
}

struct Reader<'a> {
    d: &'a [u8],
}

impl Reader<'_> {
    fn u16(&self, at: usize) -> Result<u16, LangError> {
        let b = self.d.get(at..at + 2).ok_or(LangError::Truncated(at))?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&self, at: usize) -> Result<u32, LangError> {
        let b = self.d.get(at..at + 4).ok_or(LangError::Truncated(at))?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// Self-relative pointer at `at`, shifted back by `shift` bytes.
    fn ptr(&self, at: usize, shift: usize) -> Result<usize, LangError> {
        let v = self.u32(at)? as i32 as i64;
        let target = at as i64 + v + 1 - shift as i64;
        if target < 0 || target as usize > self.d.len() {
            return Err(LangError::BadPointer { at, target });
        }
        Ok(target as usize)
    }
    fn cstr(&self, at: usize) -> Result<String, LangError> {
        let tail = self.d.get(at..).ok_or(LangError::Truncated(at))?;
        let end = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or(LangError::Unterminated(at))?;
        String::from_utf8(tail[..end].to_vec()).map_err(|_| LangError::BadUtf8(at))
    }
}

impl Dct {
    pub fn parse(d: &[u8]) -> Result<Self, LangError> {
        if d.get(..4) != Some(MAGIC.as_slice()) {
            return Err(LangError::BadMagic);
        }
        let r = Reader { d };
        let unk_04 = r.u32(0x04)?;
        let unk_08 = r.u32(0x08)?;
        let unk_0c = r.u32(0x0c)?;
        let slot_count = r.u32(0x10)? as usize;
        let unk_14 = r.u32(0x14)?;
        let table_count = r.u32(0x1c)? as usize;
        let slots_end = slot_count
            .checked_mul(SLOT_LEN)
            .and_then(|n| n.checked_add(HEADER_LEN))
            .filter(|&e| e <= d.len())
            .ok_or(LangError::Truncated(d.len()))?;

        // Table descriptors (fixed, never shifted).
        struct Desc {
            at: usize,
            ncols: usize,
            cols: usize,
            rows: usize,
            row_size: usize,
            row_count: usize,
        }
        let mut descs = Vec::with_capacity(table_count.min(64));
        if table_count > 0 {
            let first = r.ptr(0x18, 0)?;
            for t in 0..table_count {
                let at = first + t * TABLE_LEN;
                r.u32(at + TABLE_LEN - 4)?;
                descs.push(Desc {
                    at,
                    ncols: r.u32(at + 4)? as usize,
                    cols: r.ptr(at + 8, 0)?,
                    rows: r.ptr(at + 12, 0)?,
                    row_size: r.u32(at + 16)? as usize,
                    row_count: r.u32(at + 20)? as usize,
                });
            }
        }
        let desc_end = descs
            .iter()
            .map(|t| t.at + TABLE_LEN)
            .max()
            .unwrap_or(slots_end);
        // Where the blob would start if links and rows are present.
        let rows_end = descs
            .iter()
            .map(|t| t.rows + t.row_size * t.row_count)
            .max()
            .unwrap_or(desc_end)
            .max(desc_end);

        // Try "links and rows present" first, then "left out".
        let shifts = [0usize, rows_end - desc_end];
        let mut chosen = None;
        for &shift in &shifts {
            let blob = rows_end - shift;
            if d.get(blob) != Some(&0) {
                continue;
            }
            let ok = (0..slot_count).all(|i| {
                let at = HEADER_LEN + i * SLOT_LEN;
                match (r.u32(at), r.ptr(at + 4, shift)) {
                    (Ok(0), _) => true,
                    (Ok(_), Ok(p)) => p >= blob && p < d.len() && (p == blob || d[p - 1] == 0),
                    _ => false,
                }
            });
            if ok {
                chosen = Some(shift);
                break;
            }
        }
        let shift = chosen.ok_or(LangError::NoBlobShift)?;
        let rows_present = shift == 0;

        let mut tables = Vec::with_capacity(descs.len());
        for t in &descs {
            let mut columns = Vec::with_capacity(t.ncols.min(64));
            for c in 0..t.ncols {
                let at = t.cols + c * COLUMN_LEN;
                columns.push(Column {
                    name: r.cstr(r.ptr(at, shift)?)?,
                    kind: r.u32(at + 4)?,
                });
            }
            let mut rows = Vec::new();
            if rows_present {
                for k in 0..t.row_count {
                    let base = t.rows + k * t.row_size;
                    let mut row = Vec::with_capacity(columns.len());
                    for (c, col) in columns.iter().enumerate() {
                        let at = base + 4 * c;
                        row.push(match col.kind {
                            KIND_INT => Cell::Int(r.u32(at)? as i32),
                            KIND_STRING => Cell::Str(r.cstr(r.ptr(at, 0)?)?),
                            _ => Cell::Raw(r.u32(at)?),
                        });
                    }
                    rows.push(row);
                }
            }
            tables.push(Table {
                name: r.cstr(r.ptr(t.at, shift)?)?,
                columns,
                row_size: t.row_size as u32,
                row_count: t.row_count as u32,
                rows,
            });
        }

        let mut slots = Vec::with_capacity(slot_count);
        for i in 0..slot_count {
            let at = HEADER_LEN + i * SLOT_LEN;
            let hash = r.u32(at)?;
            if hash == 0 {
                slots.push(None);
                continue;
            }
            let text = r.cstr(r.ptr(at + 4, shift)?)?;
            let has_link = r.u32(at + 8)? != 0;
            let link = if has_link && rows_present {
                let l = r.ptr(at + 8, 0)?;
                Some(Link {
                    count: r.u16(l)?,
                    table: r.u16(l + 2)?,
                    row: r.u16(l + 4)?,
                })
            } else {
                None
            };
            slots.push(Some(Entry {
                hash,
                text,
                link,
                has_link,
            }));
        }
        Ok(Dct {
            unk_04,
            unk_08,
            unk_0c,
            unk_14,
            slots,
            tables,
            rows_present,
        })
    }

    /// Occupied slots.
    pub fn entries(&self) -> impl Iterator<Item = (usize, &Entry)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|e| (i, e)))
    }

    /// Look a hash up the way the table is built: start at `hash % slots`, probe forward
    /// until the hash or an empty slot.
    pub fn lookup(&self, hash: u32) -> Option<&Entry> {
        let n = self.slots.len();
        if n == 0 || hash == 0 {
            return None;
        }
        let home = hash as usize % n;
        for k in 0..n {
            match &self.slots[(home + k) % n] {
                None => return None,
                Some(e) if e.hash == hash => return Some(e),
                Some(_) => {}
            }
        }
        None
    }

    /// Probe distance of slot `i` from its home slot (`hash % slots`).
    pub fn probe_distance(&self, i: usize) -> Option<usize> {
        let n = self.slots.len();
        let e = self.slots.get(i)?.as_ref()?;
        Some((i + n - e.hash as usize % n) % n)
    }

    /// The attribute row a slot links to, with its table.
    pub fn row(&self, e: &Entry) -> Option<(&Table, &[Cell])> {
        let l = e.link?;
        let t = self.tables.get(l.table as usize)?;
        Some((t, t.rows.get(l.row as usize)?.as_slice()))
    }
}

/// String IDs joined to one language's text.
pub struct Localisation {
    ids: HashMap<String, u32>,
    pub text: Dct,
}

impl Localisation {
    /// `ids` is `StringIDs_<PLATFORM>.dct`, `text` a language `.dct`.
    pub fn new(ids: &Dct, text: Dct) -> Self {
        let ids = ids
            .entries()
            .map(|(_, e)| (e.text.to_ascii_lowercase(), e.hash))
            .collect();
        Localisation { ids, text }
    }

    /// Hash of a string ID (case-insensitive), if `StringIDs` has it.
    pub fn hash_of(&self, id: &str) -> Option<u32> {
        self.ids.get(&id.to_ascii_lowercase()).copied()
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.text.lookup(self.hash_of(id)?)
    }

    /// Text for a string ID (case-insensitive).
    pub fn get(&self, id: &str) -> Option<&str> {
        self.entry(id).map(|e| e.text.as_str())
    }

    pub fn id_count(&self) -> usize {
        self.ids.len()
    }
}

/// Parse a `.chars` glyph list.
pub fn parse_chars(d: &[u8]) -> Result<Vec<char>, LangError> {
    if d.get(..2) != Some(&[0xff, 0xfe][..]) {
        return Err(LangError::NoBom);
    }
    let body = &d[2..];
    if !body.len().is_multiple_of(2) {
        return Err(LangError::OddLength);
    }
    let units = body
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c));
    char::decode_utf16(units)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| LangError::BadUtf16)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a synthetic DICT with `slots` slots, the given (hash, text, row) entries and one
    /// table "T" with columns ("k", string) and ("n", int). `strip` leaves the links and rows
    /// out the way `StringIDs` does.
    /// (hash, text, optional (key, number) row)
    type TestEntry<'a> = (u32, &'a str, Option<(&'a str, i32)>);

    fn build(slots: usize, entries: &[TestEntry], strip: bool) -> Vec<u8> {
        let linked: Vec<_> = entries.iter().filter(|e| e.2.is_some()).collect();
        let slots_end = HEADER_LEN + slots * SLOT_LEN;
        let cols_at = slots_end;
        let desc_at = cols_at + 2 * COLUMN_LEN;
        let desc_end = desc_at + TABLE_LEN;
        let links_at = desc_end;
        let rows_at = links_at + linked.len() * LINK_LEN;
        let row_size = 8;
        let rows_end = rows_at + linked.len() * row_size;

        // String blob: leading NUL, then names and texts.
        let mut blob = vec![0u8];
        let mut add = |s: &str| {
            let at = blob.len();
            blob.extend_from_slice(s.as_bytes());
            blob.push(0);
            at
        };
        let names = [add("T"), add("k"), add("n")];
        let texts: Vec<usize> = entries.iter().map(|e| add(e.1)).collect();
        let keys: Vec<usize> = linked.iter().map(|e| add(e.2.unwrap().0)).collect();

        let full_len = rows_end + blob.len();
        let mut d = vec![0u8; full_len];
        let put =
            |d: &mut Vec<u8>, at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // Pointers always use the full (unstripped) layout, like the game's tool.
        let rel = |at: usize, target: usize| (target as i64 - at as i64 - 1) as i32 as u32;
        d[..4].copy_from_slice(MAGIC);
        put(&mut d, 0x04, 0x2000);
        put(&mut d, 0x10, slots as u32);
        put(&mut d, 0x14, 1);
        put(&mut d, 0x18, rel(0x18, desc_at));
        put(&mut d, 0x1c, 1);
        let mut li = 0;
        for (ei, &(hash, _, row)) in entries.iter().enumerate() {
            let mut s = hash as usize % slots;
            while d[HEADER_LEN + s * SLOT_LEN..][..4] != [0; 4] {
                s = (s + 1) % slots;
            }
            let at = HEADER_LEN + s * SLOT_LEN;
            put(&mut d, at, hash);
            put(&mut d, at + 4, rel(at + 4, rows_end + texts[ei]));
            if row.is_some() {
                put(&mut d, at + 8, rel(at + 8, links_at + li * LINK_LEN));
                li += 1;
            }
        }
        put(&mut d, cols_at, rel(cols_at, rows_end + names[1]));
        put(&mut d, cols_at + 4, KIND_STRING);
        put(&mut d, cols_at + 8, rel(cols_at + 8, rows_end + names[2]));
        put(&mut d, cols_at + 12, KIND_INT);
        put(&mut d, desc_at, rel(desc_at, rows_end + names[0]));
        put(&mut d, desc_at + 4, 2);
        put(&mut d, desc_at + 8, rel(desc_at + 8, cols_at));
        put(&mut d, desc_at + 12, rel(desc_at + 12, rows_at));
        put(&mut d, desc_at + 16, row_size as u32);
        put(&mut d, desc_at + 20, linked.len() as u32);
        for (k, e) in linked.iter().enumerate() {
            let l = links_at + k * LINK_LEN;
            d[l..l + 2].copy_from_slice(&1u16.to_le_bytes());
            d[l + 4..l + 6].copy_from_slice(&(k as u16).to_le_bytes());
            let r = rows_at + k * row_size;
            put(&mut d, r, rel(r, rows_end + keys[k]));
            put(&mut d, r + 4, e.2.unwrap().1 as u32);
        }
        d[rows_end..].copy_from_slice(&blob);
        if strip {
            d.drain(desc_end..rows_end);
        }
        d
    }

    #[test]
    fn parses_text_links_and_rows() {
        // 7 % 5 == 2 and 12 % 5 == 2: the second one probes to slot 3.
        let d = build(
            5,
            &[(7, "Hello", None), (12, "Line", Some(("AB1", 4)))],
            false,
        );
        let dct = Dct::parse(&d).unwrap();
        assert!(dct.rows_present);
        assert_eq!(dct.lookup(7).unwrap().text, "Hello");
        let e = dct.lookup(12).unwrap();
        assert_eq!(e.text, "Line");
        assert_eq!(dct.probe_distance(3), Some(1));
        let (t, row) = dct.row(e).unwrap();
        assert_eq!(t.name, "T");
        assert_eq!(
            t.columns[0],
            Column {
                name: "k".into(),
                kind: KIND_STRING
            }
        );
        assert_eq!(row, &[Cell::Str("AB1".into()), Cell::Int(4)]);
        assert!(dct.lookup(17).is_none());
    }

    #[test]
    fn stripped_file_shifts_blob_pointers() {
        let d = build(
            5,
            &[(7, "id_a", None), (12, "id_b", Some(("AB1", 4)))],
            true,
        );
        let dct = Dct::parse(&d).unwrap();
        assert!(!dct.rows_present);
        assert_eq!(dct.lookup(12).unwrap().text, "id_b");
        assert!(dct.lookup(12).unwrap().has_link);
        assert!(dct.tables[0].rows.is_empty());
        assert_eq!(dct.tables[0].columns[1].name, "n");
    }

    #[test]
    fn localisation_joins_ids_case_insensitively() {
        let ids = Dct::parse(&build(5, &[(7, "levelname_x", None)], true)).unwrap();
        let text = Dct::parse(&build(5, &[(7, "Level X", None)], false)).unwrap();
        let loc = Localisation::new(&ids, text);
        assert_eq!(loc.get("LevelName_X"), Some("Level X"));
        assert_eq!(loc.get("missing"), None);
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(Dct::parse(b"NOPE").unwrap_err(), LangError::BadMagic);
        let mut d = build(5, &[(7, "a", None)], false);
        d.truncate(0x30);
        assert!(Dct::parse(&d).is_err());
    }

    #[test]
    fn chars_list() {
        let mut d = vec![0xff, 0xfe];
        for c in "\u{e}A\u{e9}".encode_utf16() {
            d.extend_from_slice(&c.to_le_bytes());
        }
        assert_eq!(parse_chars(&d).unwrap(), vec!['\u{e}', 'A', 'é']);
        assert_eq!(parse_chars(&d[1..]).unwrap_err(), LangError::NoBom);
        assert_eq!(parse_chars(&d[..3]).unwrap_err(), LangError::OddLength);
    }
}
