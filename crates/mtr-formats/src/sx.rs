//! `.sx` compiled script container (`SLNG`).
//!
//! Layout (little-endian):
//!
//! ```text
//! Header (0x68 bytes):
//!   0x00 [u8; 4]  magic           "SLNG"
//!   0x04 u32      version         0x100A in every shipped file
//!   0x08 u32      endian_check    0x12345678
//!   0x0C u32      file_size       exact byte length of the file
//!   0x10 u32      source_sx_ptr   self-relative ptr -> source .sx path
//!   0x14 u32      sla_name_ptr    self-relative ptr -> .sla filename
//!   0x18 u32      code_words      number of u16 bytecode units
//!   0x1C u32      line_count      number of 8-byte debug/line records (== code_words)
//!   0x20 u32      scope_count     number of 8-byte scope records
//!   0x24 u32      table_4c_count  number of 12-byte records at section 0x4C
//!   0x28 u32      table_50_count  number of 16-byte records at section 0x50
//!   0x2C u32      table_54_count  number of 16-byte records at section 0x54 (constants?)
//!   0x30 u32      string_count    number of entries in the string table
//!   0x34 u32      table_58_count  number of 8-byte records at section 0x58 (var hash?)
//!   0x38 u32      func_slot_count number of 12-byte slots in function hash table (0x5C)
//!   0x3C u32      table_60_count  number of 8-byte records at section 0x60 (var table?)
//!   0x40 u32      code_ptr        self-relative ptr -> bytecode (always 0x68)
//!   0x44 u32      line_ptr        self-relative ptr -> line/source-map table
//!   0x48 u32      scope_ptr       self-relative ptr -> scope table
//!   0x4C u32      table_4c_ptr    self-relative ptr -> 12-byte record table
//!   0x50 u32      table_50_ptr    self-relative ptr -> 16-byte record table
//!   0x54 u32      table_54_ptr    self-relative ptr -> 16-byte record table
//!   0x58 u32      table_58_ptr    self-relative ptr -> 8-byte record table
//!   0x5C u32      func_table_ptr  self-relative ptr -> 12-byte function hash table
//!   0x60 u32      table_60_ptr    self-relative ptr -> 8-byte record table
//!   0x64 u32      string_ptr      self-relative ptr -> string offset table (u32[string_count])
//!
//! Every self-relative pointer at file offset `off` resolves to `off + 1 + value`.
//!
//! Sections (contiguous from 0x68 to EOF):
//!   0x68 .. s44          bytecode (code_words * 2 bytes)
//!   s44  .. s48          line/debug table (line_count * 8 bytes)
//!   s48  .. s4c          scope table (scope_count * 8 bytes):
//!                          u16 parent, u16 start_word, u16 end_word, u16 flags
//!   s4c  .. s50          table_4c (table_4c_count * 12 bytes)
//!   s50  .. s54          table_50 (table_50_count * 16 bytes)
//!   s54  .. s58          table_54 (table_54_count * 16 bytes)
//!   s58  .. s5c          table_58 (table_58_count * 8 bytes)
//!   s5c  .. s60          function hash table (func_slot_count * 12 bytes):
//!                          u32 name_hash, u32 name_ptr (self-rel), u32 code_word
//!                          (empty slots: hash=0, name_ptr=0, code_word=0xFFFFFFFF)
//!   s60  .. s64          table_60 (table_60_count * 8 bytes)
//!   s64  .. s64+N*4      string offset table (string_count * u32 self-rel ptrs)
//!   s64+N*4 .. p_src     NUL-terminated string pool
//!   p_src .. p_sla       source_sx NUL-terminated string
//!   p_sla .. EOF         sla_name NUL-terminated string + 0..3 NUL alignment bytes
//! ```

use thiserror::Error;

pub const HEADER_SIZE: usize = 0x68;
pub const EXPECTED_VERSION: u32 = 0x100A;
pub const ENDIAN_CHECK: u32 = 0x1234_5678;

#[derive(Debug, Error)]
pub enum SxError {
    #[error("file too small ({len} bytes, need at least {need})")]
    TooSmall { len: usize, need: usize },
    #[error("bad magic {0:?} (expected b\"SLNG\")")]
    BadMagic([u8; 4]),
    #[error("unexpected version {0:#x} (expected {EXPECTED_VERSION:#x})")]
    BadVersion(u32),
    #[error("unexpected endian check {0:#x} (expected {ENDIAN_CHECK:#x})")]
    BadEndianCheck(u32),
    #[error("header file_size {header} != actual size {actual}")]
    FileSizeMismatch { header: u32, actual: usize },
    #[error("{what} offset {offset:#x} out of bounds (len {len:#x})")]
    OutOfBounds {
        what: &'static str,
        offset: usize,
        len: usize,
    },
    #[error("{what} at {actual:#x} does not match expected {expected:#x}")]
    SectionMismatch {
        what: &'static str,
        expected: usize,
        actual: usize,
    },
    #[error("unterminated string for {what} at {offset:#x}")]
    UnterminatedString { what: &'static str, offset: usize },
    #[error("trailing non-padding bytes at {offset:#x}: {count} bytes ({non_zero} non-zero)")]
    TrailingBytes {
        offset: usize,
        count: usize,
        non_zero: usize,
    },
}

#[derive(Debug, Clone)]
pub struct SxHeader {
    pub version: u32,
    pub endian_magic: u32,
    pub file_size: u32,
    pub source_sx: String,
    pub sla_name: String,
    pub code_words: u32,
    pub line_count: u32,
    pub scope_count: u32,
    pub table_4c_count: u32,
    pub table_50_count: u32,
    pub table_54_count: u32,
    pub string_count: u32,
    pub table_58_count: u32,
    pub func_slot_count: u32,
    pub table_60_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionRange {
    pub name: &'static str,
    pub start: usize,
    pub end: usize,
}

impl SectionRange {
    pub fn len(self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeEntry {
    pub parent: u16,
    pub code_start_word: u16,
    pub code_end_word: u16,
    pub flags: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SxFunction {
    pub name: String,
    pub hash: u32,
    pub code_start_word: u32,
    pub code_end_word: u32,
}

impl SxFunction {
    /// Bytecode range in bytes relative to the start of the bytecode section (`0x68`).
    pub fn byte_range(&self) -> (usize, usize) {
        (
            self.code_start_word as usize * 2,
            self.code_end_word as usize * 2,
        )
    }

    pub fn bytecode_len(&self) -> usize {
        (self.code_end_word.saturating_sub(self.code_start_word)) as usize * 2
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarSymbol {
    pub name: String,
    pub kind: u16,
    pub array_len: u16,
    pub scope: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeImport {
    pub name: String,
    pub name_hash: u32,
    pub reserved: u32,
    /// `pushes - pops` on the VM stack, or `0x1000` for variadic natives (`sprintf`, etc.).
    pub stack_delta: i32,
}

#[derive(Debug, Clone)]
pub struct SxScript {
    pub header: SxHeader,
    pub sections: Vec<SectionRange>,
    pub bytecode: Vec<u8>,
    pub scopes: Vec<ScopeEntry>,
    pub vars: Vec<VarSymbol>,
    pub natives: Vec<NativeImport>,
    pub functions: Vec<SxFunction>,
    pub strings: Vec<String>,
    pub switch_records: Vec<(u32, u32)>,
    pub bytes_accounted: usize,
}

fn read_u16(d: &[u8], off: usize) -> Result<u16, SxError> {
    let b: [u8; 2] = d
        .get(off..off + 2)
        .ok_or(SxError::TooSmall {
            len: d.len(),
            need: off + 2,
        })?
        .try_into()
        .unwrap();
    Ok(u16::from_le_bytes(b))
}

fn read_u32(d: &[u8], off: usize) -> Result<u32, SxError> {
    let b: [u8; 4] = d
        .get(off..off + 4)
        .ok_or(SxError::TooSmall {
            len: d.len(),
            need: off + 4,
        })?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(b))
}

fn resolve_ptr(d: &[u8], field_off: usize, what: &'static str) -> Result<usize, SxError> {
    let rel = read_u32(d, field_off)? as usize;
    let target = field_off
        .checked_add(1)
        .and_then(|v| v.checked_add(rel))
        .ok_or(SxError::OutOfBounds {
            what,
            offset: usize::MAX,
            len: d.len(),
        })?;
    if target > d.len() {
        return Err(SxError::OutOfBounds {
            what,
            offset: target,
            len: d.len(),
        });
    }
    Ok(target)
}

fn read_cstr(d: &[u8], start: usize, what: &'static str) -> Result<(String, usize), SxError> {
    let rest = d.get(start..).ok_or(SxError::OutOfBounds {
        what,
        offset: start,
        len: d.len(),
    })?;
    let nul = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or(SxError::UnterminatedString {
            what,
            offset: start,
        })?;
    // Game paths and identifiers are ASCII/Latin-1.
    let s: String = rest[..nul].iter().map(|&b| b as char).collect();
    Ok((s, start + nul + 1))
}

fn check_section(
    what: &'static str,
    expected: usize,
    actual: usize,
    data_len: usize,
) -> Result<(), SxError> {
    if actual != expected {
        return Err(SxError::SectionMismatch {
            what,
            expected,
            actual,
        });
    }
    if actual > data_len {
        return Err(SxError::OutOfBounds {
            what,
            offset: actual,
            len: data_len,
        });
    }
    Ok(())
}

impl SxScript {
    pub fn parse(data: &[u8]) -> Result<Self, SxError> {
        if data.len() < HEADER_SIZE {
            return Err(SxError::TooSmall {
                len: data.len(),
                need: HEADER_SIZE,
            });
        }
        let magic: [u8; 4] = data[0..4].try_into().unwrap();
        if &magic != b"SLNG" {
            return Err(SxError::BadMagic(magic));
        }
        let version = read_u32(data, 0x04)?;
        if version != EXPECTED_VERSION {
            return Err(SxError::BadVersion(version));
        }
        let endian_magic = read_u32(data, 0x08)?;
        if endian_magic != ENDIAN_CHECK {
            return Err(SxError::BadEndianCheck(endian_magic));
        }
        let file_size = read_u32(data, 0x0C)?;
        if file_size as usize != data.len() {
            return Err(SxError::FileSizeMismatch {
                header: file_size,
                actual: data.len(),
            });
        }

        let p_src = resolve_ptr(data, 0x10, "source_sx")?;
        let p_sla = resolve_ptr(data, 0x14, "sla_name")?;
        let (source_sx, src_end) = read_cstr(data, p_src, "source_sx")?;
        let (sla_name, sla_end) = read_cstr(data, p_sla, "sla_name")?;

        let code_words = read_u32(data, 0x18)?;
        let line_count = read_u32(data, 0x1C)?;
        let scope_count = read_u32(data, 0x20)?;
        let table_4c_count = read_u32(data, 0x24)?;
        let table_50_count = read_u32(data, 0x28)?;
        let table_54_count = read_u32(data, 0x2C)?;
        let string_count = read_u32(data, 0x30)?;
        let table_58_count = read_u32(data, 0x34)?;
        let func_slot_count = read_u32(data, 0x38)?;
        let table_60_count = read_u32(data, 0x3C)?;

        let s40 = resolve_ptr(data, 0x40, "bytecode")?;
        let s44 = resolve_ptr(data, 0x44, "line_table")?;
        let s48 = resolve_ptr(data, 0x48, "scope_table")?;
        let s4c = resolve_ptr(data, 0x4C, "table_4c")?;
        let s50 = resolve_ptr(data, 0x50, "table_50")?;
        let s54 = resolve_ptr(data, 0x54, "table_54")?;
        let s58 = resolve_ptr(data, 0x58, "table_58")?;
        let s5c = resolve_ptr(data, 0x5C, "func_table")?;
        let s60 = resolve_ptr(data, 0x60, "table_60")?;
        let s64 = resolve_ptr(data, 0x64, "string_table")?;

        check_section("bytecode", HEADER_SIZE, s40, data.len())?;
        check_section("line_table", s40 + code_words as usize * 2, s44, data.len())?;
        check_section(
            "scope_table",
            s44 + line_count as usize * 8,
            s48,
            data.len(),
        )?;
        check_section("table_4c", s48 + scope_count as usize * 8, s4c, data.len())?;
        check_section(
            "table_50",
            s4c + table_4c_count as usize * 12,
            s50,
            data.len(),
        )?;
        check_section(
            "table_54",
            s50 + table_50_count as usize * 16,
            s54,
            data.len(),
        )?;
        check_section(
            "table_58",
            s54 + table_54_count as usize * 16,
            s58,
            data.len(),
        )?;
        check_section(
            "func_table",
            s58 + table_58_count as usize * 8,
            s5c,
            data.len(),
        )?;
        check_section(
            "table_60",
            s5c + func_slot_count as usize * 12,
            s60,
            data.len(),
        )?;
        check_section(
            "string_table",
            s60 + table_60_count as usize * 8,
            s64,
            data.len(),
        )?;

        let str_pool_start = s64 + string_count as usize * 4;
        if str_pool_start > p_src {
            return Err(SxError::SectionMismatch {
                what: "string_pool",
                expected: str_pool_start,
                actual: p_src,
            });
        }
        check_section("sla_name", src_end, p_sla, data.len())?;

        // Check trailing alignment bytes after sla_name.
        let tail = &data[sla_end..];
        let non_zero = tail.iter().filter(|&&b| b != 0).count();
        if tail.len() >= 4 || non_zero > 0 {
            return Err(SxError::TrailingBytes {
                offset: sla_end,
                count: tail.len(),
                non_zero,
            });
        }

        let sections = vec![
            SectionRange {
                name: "header",
                start: 0,
                end: HEADER_SIZE,
            },
            SectionRange {
                name: "bytecode",
                start: s40,
                end: s44,
            },
            SectionRange {
                name: "line_table",
                start: s44,
                end: s48,
            },
            SectionRange {
                name: "scope_table",
                start: s48,
                end: s4c,
            },
            SectionRange {
                name: "table_4c",
                start: s4c,
                end: s50,
            },
            SectionRange {
                name: "table_50",
                start: s50,
                end: s54,
            },
            SectionRange {
                name: "table_54",
                start: s54,
                end: s58,
            },
            SectionRange {
                name: "table_58",
                start: s58,
                end: s5c,
            },
            SectionRange {
                name: "func_table",
                start: s5c,
                end: s60,
            },
            SectionRange {
                name: "table_60",
                start: s60,
                end: s64,
            },
            SectionRange {
                name: "string_offsets",
                start: s64,
                end: str_pool_start,
            },
            SectionRange {
                name: "string_pool",
                start: str_pool_start,
                end: p_src,
            },
            SectionRange {
                name: "footer_strings",
                start: p_src,
                end: sla_end,
            },
            SectionRange {
                name: "tail_padding",
                start: sla_end,
                end: data.len(),
            },
        ];

        let mut scopes = Vec::with_capacity(scope_count as usize);
        for i in 0..scope_count as usize {
            let off = s48 + i * 8;
            let parent = read_u16(data, off)?;
            let code_start_word = read_u16(data, off + 2)?;
            let code_end_word = read_u16(data, off + 4)?;
            let flags = read_u16(data, off + 6)?;
            if code_start_word as u32 > code_words || code_end_word as u32 > code_words {
                return Err(SxError::OutOfBounds {
                    what: "scope code range",
                    offset: (code_end_word as usize) * 2,
                    len: code_words as usize * 2,
                });
            }
            scopes.push(ScopeEntry {
                parent,
                code_start_word,
                code_end_word,
                flags,
            });
        }

        let mut vars = Vec::with_capacity(table_4c_count as usize);
        for i in 0..table_4c_count as usize {
            let off = s4c + i * 12;
            let sp = resolve_ptr(data, off, "var name")?;
            let (name, _) = read_cstr(data, sp, "var name")?;
            let kind = read_u16(data, off + 4)?;
            let array_len = read_u16(data, off + 6)?;
            let scope = read_u32(data, off + 8)? as i32;
            vars.push(VarSymbol {
                name,
                kind,
                array_len,
                scope,
            });
        }

        let mut natives = Vec::with_capacity(table_54_count as usize);
        for i in 0..table_54_count as usize {
            let off = s54 + i * 16;
            let sp = resolve_ptr(data, off, "native name")?;
            let (name, _) = read_cstr(data, sp, "native name")?;
            let name_hash = read_u32(data, off + 4)?;
            let reserved = read_u32(data, off + 8)?;
            let stack_delta = read_u32(data, off + 12)? as i32;
            natives.push(NativeImport {
                name,
                name_hash,
                reserved,
                stack_delta,
            });
        }

        let mut strings = Vec::with_capacity(string_count as usize);
        for i in 0..string_count as usize {
            let sp = resolve_ptr(data, s64 + i * 4, "string entry")?;
            if sp < str_pool_start {
                return Err(SxError::OutOfBounds {
                    what: "string entry",
                    offset: sp,
                    len: data.len(),
                });
            }
            let (s, _) = read_cstr(data, sp, "string entry")?;
            strings.push(s);
        }

        let mut functions = Vec::new();
        for i in 0..func_slot_count as usize {
            let off = s5c + i * 12;
            let hash = read_u32(data, off)?;
            let name_rel = read_u32(data, off + 4)?;
            let code_word = read_u32(data, off + 8)?;
            if hash == 0 && name_rel == 0 && code_word == u32::MAX {
                continue;
            }
            if code_word > code_words {
                return Err(SxError::OutOfBounds {
                    what: "function code_word",
                    offset: code_word as usize * 2,
                    len: code_words as usize * 2,
                });
            }
            let sp = resolve_ptr(data, off + 4, "function name")?;
            let (name, _) = read_cstr(data, sp, "function name")?;
            functions.push(SxFunction {
                name,
                hash,
                code_start_word: code_word,
                code_end_word: code_words,
            });
        }
        functions.sort_by_key(|f| f.code_start_word);
        for i in 0..functions.len().saturating_sub(1) {
            functions[i].code_end_word = functions[i + 1].code_start_word;
        }

        let mut switch_records = Vec::with_capacity(table_60_count as usize);
        if table_60_count > 0 {
            let t60_aligned = (s60 + 3) & !3;
            let t60_end = t60_aligned + table_60_count as usize * 8;
            if t60_end > s64 {
                return Err(SxError::OutOfBounds {
                    what: "table_60",
                    offset: t60_end,
                    len: s64,
                });
            }
            for i in 0..table_60_count as usize {
                let off = t60_aligned + i * 8;
                switch_records.push((read_u32(data, off)?, read_u32(data, off + 4)?));
            }
        }

        let bytes_accounted: usize = sections.iter().map(|s| s.len()).sum();
        if bytes_accounted != data.len() {
            return Err(SxError::SectionMismatch {
                what: "total bytes accounted",
                expected: data.len(),
                actual: bytes_accounted,
            });
        }

        Ok(Self {
            header: SxHeader {
                version,
                endian_magic,
                file_size,
                source_sx,
                sla_name,
                code_words,
                line_count,
                scope_count,
                table_4c_count,
                table_50_count,
                table_54_count,
                string_count,
                table_58_count,
                func_slot_count,
                table_60_count,
            },
            sections,
            bytecode: data[s40..s44].to_vec(),
            scopes,
            vars,
            natives,
            functions,
            strings,
            switch_records,
            bytes_accounted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(buf: &mut [u8], off: usize, val: u32) {
        buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }

    fn put_ptr(buf: &mut [u8], field_off: usize, target: usize) {
        let rel = (target - field_off - 1) as u32;
        put_u32(buf, field_off, rel);
    }

    fn build_synthetic_sx() -> Vec<u8> {
        let code_words = 6u32;
        let line_count = 6u32;
        let scope_count = 1u32;
        let func_slots = 2u32;
        let native_count = 1u32;
        let strings = ["Init", "Main", "StartMotion"];

        let s40 = HEADER_SIZE;
        let s44 = s40 + code_words as usize * 2;
        let s48 = s44 + line_count as usize * 8;
        let s4c = s48 + scope_count as usize * 8;
        let s50 = s4c;
        let s54 = s50;
        let s58 = s54 + native_count as usize * 16;
        let s5c = s58;
        let s60 = s5c + func_slots as usize * 12;
        let s64 = s60;
        let str_pool_start = s64 + strings.len() * 4;

        let mut buf = vec![0u8; str_pool_start];
        buf[0..4].copy_from_slice(b"SLNG");
        put_u32(&mut buf, 0x04, EXPECTED_VERSION);
        put_u32(&mut buf, 0x08, ENDIAN_CHECK);
        put_u32(&mut buf, 0x18, code_words);
        put_u32(&mut buf, 0x1C, line_count);
        put_u32(&mut buf, 0x20, scope_count);
        put_u32(&mut buf, 0x2C, native_count);
        put_u32(&mut buf, 0x30, strings.len() as u32);
        put_u32(&mut buf, 0x38, func_slots);

        put_ptr(&mut buf, 0x40, s40);
        put_ptr(&mut buf, 0x44, s44);
        put_ptr(&mut buf, 0x48, s48);
        put_ptr(&mut buf, 0x4C, s4c);
        put_ptr(&mut buf, 0x50, s50);
        put_ptr(&mut buf, 0x54, s54);
        put_ptr(&mut buf, 0x58, s58);
        put_ptr(&mut buf, 0x5C, s5c);
        put_ptr(&mut buf, 0x60, s60);
        put_ptr(&mut buf, 0x64, s64);

        // Scope 0: parent=0xFFFF, 0..6
        buf[s48..s48 + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        buf[s48 + 4..s48 + 6].copy_from_slice(&(code_words as u16).to_le_bytes());

        // String pool
        let mut str_offs = Vec::new();
        for s in strings {
            str_offs.push(buf.len());
            buf.extend_from_slice(s.as_bytes());
            buf.push(0);
        }
        for (i, &so) in str_offs.iter().enumerate() {
            put_ptr(&mut buf, s64 + i * 4, so);
        }

        // Native import 0: "StartMotion"
        put_ptr(&mut buf, s54, str_offs[2]);
        put_u32(&mut buf, s54 + 4, 0x65FF_A5C1);
        put_u32(&mut buf, s54 + 8, 0);
        put_u32(&mut buf, s54 + 12, (-3i32) as u32);

        // Function hash table: 2 entries ("Init" at word 0, "Main" at word 2)
        put_u32(&mut buf, s5c, 0x1111_2222);
        put_ptr(&mut buf, s5c + 4, str_offs[0]);
        put_u32(&mut buf, s5c + 8, 0);

        put_u32(&mut buf, s5c + 12, 0x3333_4444);
        put_ptr(&mut buf, s5c + 12 + 4, str_offs[1]);
        put_u32(&mut buf, s5c + 12 + 8, 2);

        // Footer strings
        let p_src = buf.len();
        buf.extend_from_slice(b"test.sx\0");
        let p_sla = buf.len();
        buf.extend_from_slice(b"test.sla\0");
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }

        let len = buf.len() as u32;
        put_ptr(&mut buf, 0x10, p_src);
        put_ptr(&mut buf, 0x14, p_sla);
        put_u32(&mut buf, 0x0C, len);
        buf
    }

    #[test]
    fn parses_synthetic_sx_and_accounts_all_bytes() {
        let bytes = build_synthetic_sx();
        let sx = SxScript::parse(&bytes).unwrap();
        assert_eq!(sx.bytes_accounted, bytes.len());
        assert_eq!(sx.header.source_sx, "test.sx");
        assert_eq!(sx.header.sla_name, "test.sla");
        assert_eq!(sx.strings, vec!["Init", "Main", "StartMotion"]);
        assert_eq!(sx.natives.len(), 1);
        assert_eq!(sx.natives[0].name, "StartMotion");
        assert_eq!(sx.natives[0].stack_delta, -3);
        assert_eq!(sx.functions.len(), 2);
        assert_eq!(sx.functions[0].name, "Init");
        assert_eq!(sx.functions[0].bytecode_len(), 4);
        assert_eq!(sx.functions[1].name, "Main");
        assert_eq!(sx.functions[1].bytecode_len(), 8);
    }

    #[test]
    fn rejects_bad_magic_and_trailing_bytes() {
        let mut bad = build_synthetic_sx();
        bad[0] = b'X';
        assert!(matches!(SxScript::parse(&bad), Err(SxError::BadMagic(_))));

        let mut extra = build_synthetic_sx();
        extra.push(0xAA);
        let new_len = extra.len() as u32;
        put_u32(&mut extra, 0x0C, new_len);
        assert!(matches!(
            SxScript::parse(&extra),
            Err(SxError::TrailingBytes { non_zero: 1, .. })
        ));
    }
}
