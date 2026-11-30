//! `.sx` (`SLNG`) bytecode instruction table and disassembler.
//!
//! Bytecode lives in `0x68..s44` as `u16` words (`code_words` total). Each instruction
//! is 1, 2, or 3 `u16` words:
//! - 1-word: `[opcode]`
//! - 2-word: `[opcode, u16_operand]`
//! - 3-word: `[opcode, hi_u16, lo_u16]` (32-bit int or IEEE-754 float, big-endian word order)
//!
//! The `0x44` line/debug table has one 8-byte record `(file_ptr: u32, line: u32)` per
//! `u16` code word. Multi-word instructions share the same `(file_ptr, line)` across their
//! opcode and operand words; compiler-generated epilogues have `(0, 0)`.

use thiserror::Error;

use crate::sx::SxScript;

#[derive(Debug, Clone, Error)]
pub enum DisasmError {
    #[error("unknown opcode {opcode:#06x} at word {word_offset}")]
    UnknownOpcode { word_offset: usize, opcode: u16 },
    #[error(
        "truncated instruction {opcode:#06x} at word {word_offset} (need {need} words, end {end})"
    )]
    Truncated {
        word_offset: usize,
        opcode: u16,
        need: usize,
        end: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperandKind {
    None,
    I32,
    F32,
    Str,
    Jump,
    Call,
    ExtCall,
    Word,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Operand {
    None,
    I32(i32),
    F32(f32),
    Str(u16),
    Jump(u16),
    Call(u16),
    ExtCall(u16),
    Word(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpcodeInfo {
    pub opcode: u16,
    pub name: &'static str,
    pub len_words: usize,
    pub kind: OperandKind,
}

/// Returns metadata for an opcode, or `None` if the opcode is not in the table.
///
/// Names without proven semantics are written `op_0xNN`; guesses are noted in comments.
pub fn opcode_info(op: u16) -> Option<OpcodeInfo> {
    use OperandKind::*;
    let (name, len_words, kind) = match op {
        0x0000 => ("load_var", 2, Word), // guess: push variable/local
        0x0001 => ("op_0x01", 2, Word),  // 2-word (var/slot?)
        0x0002 => ("push_i32", 3, I32),  // proven: 32-bit int (hi, lo)
        0x0003 => ("push_f32", 3, F32),  // proven: 32-bit float (hi, lo)
        0x0004 => ("push_str", 2, Str),  // proven: string table index < string_count
        0x0005 => ("op_0x05", 1, None),
        0x0006 => ("store_var", 2, Word), // guess: pop/store variable
        0x0007 => ("op_0x07", 2, Word),
        0x0008 => ("op_0x08", 2, Word),
        0x0009 => ("op_0x09", 1, None),
        0x000A => ("op_0x0a", 2, Word),
        0x000B => ("push_self", 1, None), // guess: pushes self actor onto stack
        0x000C => ("op_0x0c", 1, None),
        0x000D => ("op_0x0d", 1, None),
        0x000E => ("op_0x0e", 1, None),
        0x000F => ("op_0x0f", 1, None),
        0x0010 => ("op_0x10", 1, None), // guess: equality comparison
        0x0011 => ("op_0x11", 1, None),
        0x0012 => ("op_0x12", 1, None),
        0x0013 => ("op_0x13", 1, None),
        0x0014 => ("op_0x14", 1, None),
        0x0015 => ("op_0x15", 1, None),
        0x0016 => ("op_0x16", 1, None),
        0x0017 => ("op_0x17", 1, None),
        0x0018 => ("op_0x18", 1, None),
        0x0019 => ("op_0x19", 1, None),
        0x001B => ("op_0x1b", 1, None),
        0x001C => ("op_0x1c", 1, None),
        0x001D => ("op_0x1d", 1, None),
        0x001E => ("op_0x1e", 1, None),
        0x001F => ("op_0x1f", 1, None),
        0x0020 => ("op_0x20", 1, None),
        0x0021 => ("op_0x21", 1, None),
        0x0022 => ("jcc_22", 2, Jump), // proven: branch target in function
        0x0023 => ("jz", 2, Jump),     // guess: jump if false; proven branch target
        0x0024 => ("jcc_24", 2, Jump), // proven: branch target in function
        0x0025 => ("jcc_25", 2, Jump), // proven: branch target in function
        0x0026 => ("jmp", 2, Jump),    // proven: unconditional jump in script
        0x0027 => ("call", 2, Call),   // proven: targets 0x5C function entry
        0x0028 => ("call_ext", 2, ExtCall), // proven: index < table_54_count
        0x0029 => ("op_0x29", 1, None), // guess: pop / discard or return value
        0x002A => ("op_0x2a", 2, Word),
        0x002B => ("jcc_2b", 2, Jump), // proven: branch target in function
        0x002C => ("op_0x2c", 1, None),
        0x002D => ("op_0x2d", 1, None),
        0x002E => ("ret", 1, None), // guess: return at function/script end
        0x002F => ("op_0x2f", 1, None), // guess: sleep / wait
        0x0030 => ("op_0x30", 1, None),
        0x0031 => ("op_0x31", 1, None),
        0x0032 => ("op_0x32", 1, None), // guess: yield / frame boundary
        _ => return Option::None,
    };
    Some(OpcodeInfo {
        opcode: op,
        name,
        len_words,
        kind,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Instr {
    pub word_offset: usize,
    pub raw: Vec<u16>,
    pub opcode: u16,
    pub name: &'static str,
    pub operand: Operand,
}

#[derive(Debug, Clone)]
pub struct FunctionDisasm {
    pub name: String,
    pub start_word: usize,
    pub end_word: usize,
    pub result: Result<Vec<Instr>, DisasmError>,
}

/// Converts raw bytecode bytes (`0x68..s44`) into `u16` words.
pub fn code_words(bytecode: &[u8]) -> Vec<u16> {
    bytecode
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| u16::from_le_bytes(b))
        .collect()
}

/// Disassembles `words[start..end]`, checking every instruction stays within `end`.
pub fn disassemble_range(
    words: &[u16],
    start: usize,
    end: usize,
) -> Result<Vec<Instr>, DisasmError> {
    let mut out = Vec::new();
    let mut pc = start;
    while pc < end {
        let op = words[pc];
        let info = opcode_info(op).ok_or(DisasmError::UnknownOpcode {
            word_offset: pc,
            opcode: op,
        })?;
        if pc + info.len_words > end {
            return Err(DisasmError::Truncated {
                word_offset: pc,
                opcode: op,
                need: info.len_words,
                end,
            });
        }
        let raw = words[pc..pc + info.len_words].to_vec();
        let operand = match info.kind {
            OperandKind::None => Operand::None,
            OperandKind::I32 => {
                let bits = ((raw[1] as u32) << 16) | (raw[2] as u32);
                Operand::I32(bits as i32)
            }
            OperandKind::F32 => {
                let bits = ((raw[1] as u32) << 16) | (raw[2] as u32);
                Operand::F32(f32::from_bits(bits))
            }
            OperandKind::Str => Operand::Str(raw[1]),
            OperandKind::Jump => Operand::Jump(raw[1]),
            OperandKind::Call => Operand::Call(raw[1]),
            OperandKind::ExtCall => Operand::ExtCall(raw[1]),
            OperandKind::Word => Operand::Word(raw[1]),
        };
        out.push(Instr {
            word_offset: pc,
            raw,
            opcode: op,
            name: info.name,
            operand,
        });
        pc += info.len_words;
    }
    Ok(out)
}

/// Builds non-overlapping `(name, start_word, end_word)` ranges covering `0..code_words`
/// and disassembles each one.
pub fn disassemble(script: &SxScript) -> Vec<FunctionDisasm> {
    let words = code_words(&script.bytecode);
    let total = words.len();
    let mut ranges: Vec<(String, usize, usize)> = Vec::new();

    if script.functions.is_empty() {
        if total > 0 {
            ranges.push(("<main>".to_owned(), 0, total));
        }
    } else {
        let first = script.functions[0].code_start_word as usize;
        if first > 0 {
            ranges.push(("<entry_0>".to_owned(), 0, first));
        }
        for f in &script.functions {
            let s = f.code_start_word as usize;
            let e = f.code_end_word as usize;
            if s < e {
                ranges.push((f.name.clone(), s, e));
            }
        }
    }

    ranges
        .into_iter()
        .map(|(name, start_word, end_word)| {
            let result = disassemble_range(&words, start_word, end_word);
            FunctionDisasm {
                name,
                start_word,
                end_word,
                result,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disassembles_synthetic_instructions() {
        // push_str 1; push_i32 99999; call 5; jmp 0; ret
        let words = [
            0x0004, 0x0001, // push_str 1
            0x0002, 0x0001, 0x869F, // push_i32 99999
            0x0027, 0x0005, // call 5
            0x0026, 0x0000, // jmp 0
            0x002E, // ret
        ];
        let instrs = disassemble_range(&words, 0, words.len()).unwrap();
        assert_eq!(instrs.len(), 5);
        assert_eq!(instrs[0].operand, Operand::Str(1));
        assert_eq!(instrs[1].operand, Operand::I32(99_999));
        assert_eq!(instrs[2].operand, Operand::Call(5));
        assert_eq!(instrs[3].operand, Operand::Jump(0));
        assert_eq!(instrs[4].operand, Operand::None);
    }

    #[test]
    fn rejects_unknown_and_truncated_opcodes() {
        let bad = [0x00FFu16];
        assert!(matches!(
            disassemble_range(&bad, 0, 1),
            Err(DisasmError::UnknownOpcode {
                word_offset: 0,
                opcode: 0x00FF
            })
        ));

        let trunc = [0x0002u16, 0x0000];
        assert!(matches!(
            disassemble_range(&trunc, 0, 2),
            Err(DisasmError::Truncated {
                word_offset: 0,
                opcode: 0x0002,
                need: 3,
                end: 2
            })
        ));
    }
}
