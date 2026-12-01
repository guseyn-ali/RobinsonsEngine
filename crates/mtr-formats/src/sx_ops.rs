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
    pub pops: usize,
    pub pushes: usize,
}

/// Returns metadata for an opcode, or `None` if the opcode is not in the table.
///
/// Names without proven semantics are written `op_0xNN`; guesses are noted in comments.
pub fn opcode_info(op: u16) -> Option<OpcodeInfo> {
    use OperandKind::*;
    let (name, len_words, kind, pops, pushes) = match op {
        0x0000 => ("load_var", 2, Word, 0, 1),
        0x0001 => ("load_array", 2, Word, 1, 1),
        0x0002 => ("push_i32", 3, I32, 0, 1),
        0x0003 => ("push_f32", 3, F32, 0, 1),
        0x0004 => ("push_str", 2, Str, 0, 1),
        0x0005 => ("pop", 1, None, 1, 0),
        0x0006 => ("store_var", 2, Word, 1, 0),
        0x0007 => ("op_0x07", 2, Word, 1, 0),
        0x0008 => ("store_array", 2, Word, 2, 1),
        0x0009 => ("dup", 1, None, 1, 2),
        0x000A => ("op_0x0a", 2, Word, 1, 0),
        0x000B => ("push_self", 1, None, 0, 1),
        0x000C => ("lt", 1, None, 2, 1),
        0x000D => ("op_0x0d", 1, None, 2, 1),
        0x000E => ("op_0x0e", 1, None, 2, 1),
        0x000F => ("op_0x0f", 1, None, 2, 1),
        0x0010 => ("eq", 1, None, 2, 1),
        0x0011 => ("op_0x11", 1, None, 2, 1),
        0x0012 => ("add", 1, None, 2, 1),
        0x0013 => ("op_0x13", 1, None, 2, 1),
        0x0014 => ("op_0x14", 1, None, 2, 1),
        0x0015 => ("op_0x15", 1, None, 2, 1),
        0x0016 => ("op_0x16", 1, None, 2, 1),
        0x0017 => ("op_0x17", 1, None, 1, 1),
        0x0018 => ("i2f", 1, None, 1, 1),
        0x0019 => ("op_0x19", 1, None, 2, 1),
        0x001B => ("op_0x1b", 1, None, 1, 1),
        0x001C => ("not", 1, None, 1, 1),
        0x001D => ("op_0x1d", 1, None, 1, 1),
        0x001E => ("op_0x1e", 1, None, 2, 1),
        0x001F => ("op_0x1f", 1, None, 2, 1),
        0x0020 => ("op_0x20", 1, None, 2, 1),
        0x0021 => ("op_0x21", 1, None, 1, 1),
        0x0022 => ("jcc_22", 2, Jump, 1, 0),
        0x0023 => ("jz", 2, Jump, 1, 0),
        0x0024 => ("jnz_or", 2, Jump, 1, 0),
        0x0025 => ("jz_and", 2, Jump, 1, 0),
        0x0026 => ("jmp", 2, Jump, 0, 0),
        0x0027 => ("call", 2, Call, 0, 0),
        0x0028 => ("call_ext", 2, ExtCall, 0, 0),
        0x0029 => ("return", 1, None, 0, 0),
        0x002A => ("op_0x2a", 2, Word, 1, 0),
        0x002B => ("jcc_2b", 2, Jump, 0, 0),
        0x002C => ("op_0x2c", 1, None, 0, 0),
        0x002D => ("op_0x2d", 1, None, 0, 0),
        0x002E => ("ret", 1, None, 0, 0),
        0x002F => ("wait", 1, None, 1, 0),
        0x0030 => ("debug_log", 1, None, 0, 0),
        0x0031 => ("op_0x31", 1, None, 0, 0),
        0x0032 => ("yield", 1, None, 0, 0),
        _ => return Option::None,
    };
    Some(OpcodeInfo {
        opcode: op,
        name,
        len_words,
        kind,
        pops,
        pushes,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackSummary {
    pub consistent: usize,
    pub total: usize,
    pub fn_deltas: std::collections::BTreeMap<usize, i32>,
}

fn check_fn_stack(
    instrs: &[Instr],
    start: usize,
    end: usize,
    script: &SxScript,
    fn_deltas: &std::collections::BTreeMap<usize, i32>,
) -> Option<Result<i32, ()>> {
    use std::collections::{BTreeMap, BTreeSet};
    let by_pc: BTreeMap<usize, &Instr> = instrs.iter().map(|i| (i.word_offset, i)).collect();
    let mut depth_at: BTreeMap<usize, i32> = BTreeMap::new();
    depth_at.insert(start, 0);
    let mut wl = vec![start];
    let mut ret_depths: BTreeSet<i32> = BTreeSet::new();
    let mut prev: Option<&Instr> = None;

    while let Some(mut pc) = wl.pop() {
        let mut depth = depth_at[&pc];
        while pc < end {
            let Some(&ins) = by_pc.get(&pc) else {
                return Some(Err(()));
            };
            let (pops, pushes): (i32, i32) = match ins.opcode {
                0x0028 => {
                    let Operand::ExtCall(idx) = ins.operand else {
                        return Some(Err(()));
                    };
                    let Some(nat) = script.natives.get(idx as usize) else {
                        return Some(Err(()));
                    };
                    if nat.stack_delta == 0x1000 {
                        if let Some(p) = prev {
                            if let Operand::I32(argc) = p.operand {
                                (argc.max(0) + 1, 1)
                            } else {
                                (1, 1)
                            }
                        } else {
                            (1, 1)
                        }
                    } else if nat.stack_delta < 0 {
                        (-nat.stack_delta, 0)
                    } else {
                        (0, nat.stack_delta)
                    }
                }
                0x0030 => {
                    if let Some(p) = prev {
                        if let Operand::I32(argc) = p.operand {
                            (argc.max(0) + 1, 0)
                        } else {
                            (1, 0)
                        }
                    } else {
                        (1, 0)
                    }
                }
                0x0027 => {
                    let Operand::Call(tgt) = ins.operand else {
                        return Some(Err(()));
                    };
                    let &delta = fn_deltas.get(&(tgt as usize))?;
                    if delta < 0 {
                        (-delta, 0)
                    } else {
                        (0, delta)
                    }
                }
                _ => {
                    let info = opcode_info(ins.opcode)?;
                    (info.pops as i32, info.pushes as i32)
                }
            };
            let new_depth = depth - pops + pushes;
            prev = Some(ins);
            let nxt = pc + ins.raw.len();
            match ins.opcode {
                0x0024 | 0x0025 => {
                    if let Operand::Jump(t) = ins.operand {
                        let tu = t as usize;
                        if tu < end {
                            if let Some(&d) = depth_at.get(&tu) {
                                if d != depth {
                                    return Some(Err(()));
                                }
                            } else {
                                depth_at.insert(tu, depth);
                                wl.push(tu);
                            }
                        }
                    }
                    pc = nxt;
                    depth = new_depth;
                    if let Some(&d) = depth_at.get(&pc) {
                        if d != depth {
                            return Some(Err(()));
                        }
                        break;
                    }
                    depth_at.insert(pc, depth);
                }
                0x0022 | 0x0023 | 0x002B => {
                    if let Operand::Jump(t) = ins.operand {
                        let tu = t as usize;
                        if tu < end {
                            if let Some(&d) = depth_at.get(&tu) {
                                if d != new_depth {
                                    return Some(Err(()));
                                }
                            } else {
                                depth_at.insert(tu, new_depth);
                                wl.push(tu);
                            }
                        }
                    }
                    pc = nxt;
                    depth = new_depth;
                    if let Some(&d) = depth_at.get(&pc) {
                        if d != depth {
                            return Some(Err(()));
                        }
                        break;
                    }
                    depth_at.insert(pc, depth);
                }
                0x0026 => {
                    if let Operand::Jump(t) = ins.operand {
                        let tu = t as usize;
                        if tu >= start && tu < end {
                            if let Some(&d) = depth_at.get(&tu) {
                                if d != new_depth {
                                    return Some(Err(()));
                                }
                            } else {
                                depth_at.insert(tu, new_depth);
                                wl.push(tu);
                            }
                        } else {
                            ret_depths.insert(new_depth);
                        }
                    }
                    break;
                }
                0x0029 | 0x002E => {
                    ret_depths.insert(new_depth);
                    break;
                }
                _ => {
                    pc = nxt;
                    depth = new_depth;
                    if pc < end {
                        if let Some(&d) = depth_at.get(&pc) {
                            if d != depth {
                                return Some(Err(()));
                            }
                            break;
                        }
                        depth_at.insert(pc, depth);
                    } else {
                        ret_depths.insert(depth);
                    }
                }
            }
        }
    }
    if ret_depths.len() > 1 {
        return Some(Err(()));
    }
    Some(Ok(ret_depths.into_iter().next().unwrap_or(0)))
}

/// Runs fixed-point stack-depth consistency analysis across all functions in a script.
pub fn analyze_stack(script: &SxScript) -> StackSummary {
    use std::collections::BTreeMap;
    let dis = disassemble(script);
    let total = dis.len();
    let mut fn_deltas: BTreeMap<usize, i32> = BTreeMap::new();
    let mut done: BTreeMap<usize, bool> = BTreeMap::new();

    for _ in 0..=total {
        let mut changed = false;
        for fd in &dis {
            if done.contains_key(&fd.start_word) {
                continue;
            }
            let Ok(instrs) = &fd.result else {
                done.insert(fd.start_word, false);
                changed = true;
                continue;
            };
            if let Some(res) =
                check_fn_stack(instrs, fd.start_word, fd.end_word, script, &fn_deltas)
            {
                match res {
                    Ok(delta) => {
                        fn_deltas.insert(fd.start_word, delta);
                        done.insert(fd.start_word, true);
                    }
                    Err(()) => {
                        done.insert(fd.start_word, false);
                    }
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let consistent = done.values().filter(|&&v| v).count();
    StackSummary {
        consistent,
        total,
        fn_deltas,
    }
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

    #[test]
    fn stack_checker_accepts_balanced_and_rejects_mismatch() {
        use crate::sx::{SxHeader, SxScript};
        let empty_sx = SxScript {
            header: SxHeader {
                version: 0x100A,
                endian_magic: 0x1234_5678,
                file_size: 0,
                source_sx: String::new(),
                sla_name: String::new(),
                code_words: 0,
                line_count: 0,
                scope_count: 0,
                table_4c_count: 0,
                table_50_count: 0,
                table_54_count: 0,
                string_count: 0,
                table_58_count: 0,
                func_slot_count: 0,
                table_60_count: 0,
            },
            sections: vec![],
            bytecode: vec![],
            scopes: vec![],
            natives: vec![],
            functions: vec![],
            strings: vec![],
            bytes_accounted: 0,
        };
        // Balanced: push_i32 1; jz 8; push_i32 2; store_var 0; ret
        let ok_words = [
            0x0002, 0x0000, 0x0001, // w0: push_i32 1
            0x0023, 0x0008, // w3: jz w8
            0x0002, 0x0000, 0x0002, // w5: push_i32 2
            0x0006, 0x0000, // w8? no w8 is store_var; w10 is ret
            0x002E,
        ];
        // Wait: w5 is push_i32 (3 words -> ends at w8), w8 is store_var (depth 1 -> 0).
        // So jz should jump to w10 (depth 0)!
        let mut ok_words = ok_words;
        ok_words[4] = 10;
        let instrs = disassemble_range(&ok_words, 0, ok_words.len()).unwrap();
        let deltas = std::collections::BTreeMap::new();
        assert_eq!(
            check_fn_stack(&instrs, 0, ok_words.len(), &empty_sx, &deltas),
            Some(Ok(0))
        );

        // Mismatch: jz jumps to w8 where depth is 0 instead of 1!
        ok_words[4] = 8;
        let bad_instrs = disassemble_range(&ok_words, 0, ok_words.len()).unwrap();
        assert_eq!(
            check_fn_stack(&bad_instrs, 0, ok_words.len(), &empty_sx, &deltas),
            Some(Err(()))
        );
    }
}
