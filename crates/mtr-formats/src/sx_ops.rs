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
        0x000A => ("swap", 2, Word, 0, 0),
        0x000B => ("push_self", 1, None, 0, 1),
        0x000C => ("lt", 1, None, 2, 1),
        0x000D => ("le", 1, None, 2, 1),
        0x000E => ("gt", 1, None, 2, 1),
        0x000F => ("ge", 1, None, 2, 1),
        0x0010 => ("eq", 1, None, 2, 1),
        0x0011 => ("ne", 1, None, 2, 1),
        0x0012 => ("add", 1, None, 2, 1),
        0x0013 => ("sub", 1, None, 2, 1),
        0x0014 => ("mul", 1, None, 2, 1),
        0x0015 => ("div", 1, None, 2, 1),
        0x0016 => ("mod", 1, None, 2, 1),
        0x0017 => ("neg", 1, None, 1, 1),
        0x0018 => ("abs", 1, None, 1, 1),
        0x0019 => ("shl", 1, None, 2, 1),
        0x001B => ("to_bool", 1, None, 1, 1),
        0x001C => ("or_bool", 1, None, 1, 1),
        0x001D => ("lnot", 1, None, 1, 1),
        0x001E => ("bit_and", 1, None, 2, 1),
        0x001F => ("bit_or", 1, None, 2, 1),
        0x0020 => ("bit_xor", 1, None, 2, 1),
        0x0021 => ("op_0x21", 1, None, 1, 1),
        0x0022 => ("jcc_22", 2, Jump, 1, 0),
        0x0023 => ("jz", 2, Jump, 1, 0),
        0x0024 => ("jnz_or", 2, Jump, 1, 0),
        0x0025 => ("jz_and", 2, Jump, 1, 0),
        0x0026 => ("jmp", 2, Jump, 0, 0),
        0x0027 => ("call", 2, Call, 0, 0),
        0x0028 => ("call_ext", 2, ExtCall, 0, 0),
        0x0029 => ("return", 1, None, 0, 0),
        // Proven (E22): pops a value, operand = header index in `SxScript::switch_records`.
        0x002A => ("switch", 2, Word, 1, 0),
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

/// Animation scripts (`data/characters/*.sx`, named by `.AP` `anim1`) hold one function per
/// action, e.g. `fn BlAr { SG_StartMotion("BACKLEFT_ACROSSRIGHT", 0, 0, 0); while
/// !MotionEnded(0) { wait } EndAction("BlAr") }`. Returns `(function name, motion)` for every
/// function whose first call to `SG_StartMotion` takes a literal motion name as its first of
/// four arguments (the `push_str` four instructions before the call).
pub fn action_start_motions(script: &SxScript) -> Vec<(String, String)> {
    let Some(target) = script
        .functions
        .iter()
        .find(|f| f.name.eq_ignore_ascii_case("SG_StartMotion"))
        .map(|f| f.code_start_word)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for f in disassemble(script) {
        let Ok(instrs) = &f.result else {
            continue;
        };
        let Some(ci) = instrs
            .iter()
            .position(|i| i.operand == Operand::Call(target as u16))
        else {
            continue;
        };
        let motion = ci.checked_sub(4).and_then(|k| match instrs[k].operand {
            Operand::Str(s) if instrs[k].opcode == 0x0004 => script.strings.get(s as usize),
            _ => None,
        });
        if let Some(m) = motion {
            out.push((f.name.clone(), m.clone()));
        }
    }
    out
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

fn var_label(script: &SxScript, w: u16) -> String {
    let signed = w as i16;
    if signed < 0 {
        format!("slot_{signed}")
    } else if let Some(v) = script.vars.get(w as usize) {
        v.name.clone()
    } else {
        format!("var_{w}")
    }
}

fn pop_arg(stack: &mut Vec<(String, bool)>, clean: &mut bool) -> String {
    if let Some((e, _)) = stack.pop() {
        e
    } else {
        *clean = false;
        "<underflow>".to_owned()
    }
}

/// Pretty-prints one disassembled function with folded stack expressions.
/// Returns `(lines, clean)` where `clean` is `false` if any unknown/underflow fallback was hit.
pub fn pretty_function(
    script: &SxScript,
    fd: &FunctionDisasm,
    fn_deltas: &std::collections::BTreeMap<usize, i32>,
) -> (Vec<String>, bool) {
    use std::collections::{BTreeMap, BTreeSet};
    let Ok(instrs) = &fd.result else {
        return (vec!["  <decode error>".to_owned()], false);
    };
    let func_at: BTreeMap<u16, &str> = script
        .functions
        .iter()
        .map(|f| (f.code_start_word as u16, f.name.as_str()))
        .collect();
    let targets: BTreeSet<usize> = instrs
        .iter()
        .filter_map(|i| match i.operand {
            Operand::Jump(t) => Some(t as usize),
            _ => None,
        })
        .collect();

    let mut lines = Vec::new();
    let mut stack: Vec<(String, bool)> = Vec::new(); // (expr, already_emitted)
                                                     // Leading store_var / op_0x07 at function entry pop caller-pushed parameters.
    let param_count = instrs
        .iter()
        .take_while(|i| matches!(i.opcode, 0x0006 | 0x0007))
        .count();
    for i in (0..param_count).rev() {
        stack.push((format!("arg{i}"), false));
    }
    let mut clean = true;

    for (idx_i, ins) in instrs.iter().enumerate() {
        if targets.contains(&ins.word_offset) {
            lines.push(format!("L_w{}:", ins.word_offset));
        }
        match ins.opcode {
            0x0000 => {
                let Operand::Word(w) = ins.operand else {
                    continue;
                };
                stack.push((var_label(script, w), false));
            }
            0x0001 => {
                let Operand::Word(w) = ins.operand else {
                    continue;
                };
                let idx = pop_arg(&mut stack, &mut clean);
                stack.push((format!("{}[{idx}]", var_label(script, w)), false));
            }
            0x0002 => {
                let Operand::I32(v) = ins.operand else {
                    continue;
                };
                stack.push((format!("{v}"), false));
            }
            0x0003 => {
                let Operand::F32(v) = ins.operand else {
                    continue;
                };
                stack.push((format!("{v}"), false));
            }
            0x0004 => {
                let Operand::Str(idx) = ins.operand else {
                    continue;
                };
                let s = script
                    .strings
                    .get(idx as usize)
                    .map_or("<oob>", String::as_str);
                stack.push((format!("{s:?}"), false));
            }
            0x0005 => {
                if let Some((e, emitted)) = stack.pop() {
                    if !emitted {
                        lines.push(format!("  {e};"));
                    }
                }
            }
            0x0006 => {
                let Operand::Word(w) = ins.operand else {
                    continue;
                };
                let val = pop_arg(&mut stack, &mut clean);
                lines.push(format!("  {} = {val};", var_label(script, w)));
            }
            0x0007 => {
                let Operand::Word(w) = ins.operand else {
                    continue;
                };
                let val = pop_arg(&mut stack, &mut clean);
                lines.push(format!("  {} := {val};", var_label(script, w)));
            }
            0x0008 => {
                let Operand::Word(w) = ins.operand else {
                    continue;
                };
                let idx = pop_arg(&mut stack, &mut clean);
                let val = pop_arg(&mut stack, &mut clean);
                let lhs = format!("{}[{idx}]", var_label(script, w));
                lines.push(format!("  {lhs} = {val};"));
                stack.push((lhs, true));
            }
            0x0009 => {
                let top = pop_arg(&mut stack, &mut clean);
                stack.push((top.clone(), false));
                stack.push((top, false));
            }
            0x000A => {
                let Operand::Word(w) = ins.operand else {
                    continue;
                };
                let (d1, d2) = ((w >> 8) as usize, (w & 0xFF) as usize);
                let len = stack.len();
                if len > d1.max(d2) {
                    stack.swap(len - 1 - d1, len - 1 - d2);
                } else {
                    clean = false;
                }
            }
            0x000B => stack.push(("self".to_owned(), false)),
            0x000C..=0x0016 | 0x0019 | 0x001E..=0x0020 => {
                let op_sym = match ins.opcode {
                    0x000C => "<",
                    0x000D => "<=",
                    0x000E => ">",
                    0x000F => ">=",
                    0x0010 => "==",
                    0x0011 => "!=",
                    0x0012 => "+",
                    0x0013 => "-",
                    0x0014 => "*",
                    0x0015 => "/",
                    0x0016 => "%",
                    0x0019 => "<<",
                    0x001E => "&",
                    0x001F => "|",
                    0x0020 => "^",
                    _ => "?",
                };
                let rhs = pop_arg(&mut stack, &mut clean);
                let lhs = pop_arg(&mut stack, &mut clean);
                stack.push((format!("({lhs} {op_sym} {rhs})"), false));
            }
            0x0017 => {
                let x = pop_arg(&mut stack, &mut clean);
                stack.push((format!("(-{x})"), false));
            }
            0x0018 => {
                let x = pop_arg(&mut stack, &mut clean);
                stack.push((format!("abs({x})"), false));
            }
            0x001B | 0x001C => {
                let x = pop_arg(&mut stack, &mut clean);
                stack.push((format!("bool({x})"), false));
            }
            0x001D => {
                let x = pop_arg(&mut stack, &mut clean);
                stack.push((format!("!{x}"), false));
            }
            0x0021 => {
                let x = pop_arg(&mut stack, &mut clean);
                stack.push((format!("op_0x21({x})"), false));
            }
            0x0022 | 0x0023 => {
                let Operand::Jump(t) = ins.operand else {
                    continue;
                };
                let cond = pop_arg(&mut stack, &mut clean);
                let kw = if ins.opcode == 0x0023 {
                    "if !"
                } else {
                    "if_22 "
                };
                lines.push(format!("  {kw}({cond}) goto L_w{t};"));
            }
            0x0024 | 0x0025 => {
                let Operand::Jump(t) = ins.operand else {
                    continue;
                };
                let cond = pop_arg(&mut stack, &mut clean);
                let label = if ins.opcode == 0x0025 { "&&" } else { "||" };
                lines.push(format!("  if_sc({label} {cond}) goto L_w{t};"));
            }
            0x0026 => {
                let Operand::Jump(t) = ins.operand else {
                    continue;
                };
                if let Some(fname) = func_at.get(&t) {
                    lines.push(format!("  goto {fname} (w{t});"));
                } else {
                    lines.push(format!("  goto L_w{t};"));
                }
            }
            0x0027 => {
                let Operand::Call(t) = ins.operand else {
                    continue;
                };
                let fname = func_at.get(&t).copied().unwrap_or("?");
                let delta = fn_deltas.get(&(t as usize)).copied().unwrap_or(0);
                let next_uses = instrs.get(idx_i + 1).is_some_and(
                    |n| matches!(n.opcode, 0x0005..=0x000A | 0x000C..=0x0025 | 0x002A),
                );
                let ret = if delta > 0 || next_uses { 1 } else { 0 };
                let arity = (ret - delta).max(0) as usize;
                let mut args = Vec::with_capacity(arity);
                for _ in 0..arity {
                    args.push(pop_arg(&mut stack, &mut clean));
                }
                args.reverse();
                let call_expr = format!("{fname}({})", args.join(", "));
                if ret > 0 {
                    stack.push((call_expr, false));
                } else {
                    lines.push(format!("  call {call_expr};"));
                }
            }
            0x0028 => {
                let Operand::ExtCall(idx) = ins.operand else {
                    continue;
                };
                let Some(nat) = script.natives.get(idx as usize) else {
                    lines.push(format!("  <oob native #{idx}>;"));
                    clean = false;
                    continue;
                };
                if nat.stack_delta == 0x1000 {
                    let argc_expr = pop_arg(&mut stack, &mut clean);
                    let argc = argc_expr.parse::<usize>().unwrap_or(0);
                    let mut args = Vec::with_capacity(argc);
                    for _ in 0..argc {
                        args.push(pop_arg(&mut stack, &mut clean));
                    }
                    args.reverse();
                    stack.push((format!("{}({})", nat.name, args.join(", ")), false));
                } else {
                    let next_uses = instrs.get(idx_i + 1).is_some_and(
                        |n| matches!(n.opcode, 0x0005..=0x000A | 0x000C..=0x0025 | 0x002A),
                    );
                    let ret: i32 = if nat.stack_delta >= 2 {
                        if nat.stack_delta == 2 {
                            3
                        } else {
                            nat.stack_delta
                        }
                    } else if nat.stack_delta > 0 || next_uses {
                        1
                    } else {
                        0
                    };
                    let arity = (ret - nat.stack_delta).max(0) as usize;
                    let mut args = Vec::with_capacity(arity);
                    for _ in 0..arity {
                        args.push(pop_arg(&mut stack, &mut clean));
                    }
                    args.reverse();
                    let call_expr = format!("{}({})", nat.name, args.join(", "));
                    if ret == 0 {
                        lines.push(format!("  {call_expr};"));
                    } else if ret == 1 {
                        stack.push((call_expr, false));
                    } else {
                        lines.push(format!("  let tmp = {call_expr};"));
                        for k in 0..ret {
                            stack.push((format!("tmp.{k}"), true));
                        }
                    }
                }
            }
            0x0029 => {
                if let Some((val, _)) = stack.pop() {
                    lines.push(format!("  return {val};"));
                } else {
                    lines.push("  return;".to_owned());
                }
            }
            0x002A => {
                let Operand::Word(w) = ins.operand else {
                    continue;
                };
                let val = pop_arg(&mut stack, &mut clean);
                lines.push(format!(
                    "  switch ({val}) /* table #{w}, {} cases */;",
                    script.switch_records.get(w as usize).map_or(0, |r| r.0)
                ));
            }
            0x002B => {
                let Operand::Jump(t) = ins.operand else {
                    continue;
                };
                lines.push(format!("  try_begin -> L_w{t};"));
            }
            0x002C => lines.push("  catch:".to_owned()),
            0x002D => lines.push("  try_end;".to_owned()),
            0x002E => lines.push("  ret;".to_owned()),
            0x002F => {
                let dur = pop_arg(&mut stack, &mut clean);
                lines.push(format!("  wait({dur});"));
            }
            0x0030 => {
                let argc_expr = pop_arg(&mut stack, &mut clean);
                let argc = argc_expr.parse::<usize>().unwrap_or(0);
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(pop_arg(&mut stack, &mut clean));
                }
                args.reverse();
                lines.push(format!("  debug_log({});", args.join(", ")));
            }
            0x0032 => lines.push("  yield;".to_owned()),
            _ => {
                clean = false;
                lines.push(format!("  <unknown {:#06x}>;", ins.opcode));
            }
        }
    }
    (lines, clean)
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
    fn action_start_motions_reads_literal_first_argument() {
        use crate::sx::{SxFunction, SxHeader};
        // fn BlAr (w0..14): SG_StartMotion("BACKLEFT_ACROSSRIGHT", 0, 0, 0); ret
        // fn Play (w14..28): SG_StartMotion(motion_var, 0, 0, 0); ret   (not literal: skipped)
        // fn SG_StartMotion (w28..29): ret
        let words: Vec<u16> = vec![
            0x0004, 0, 0x0002, 0, 0, 0x0002, 0, 0, 0x0002, 0, 0, 0x0027, 28, 0x002E, //
            0x0000, 0, 0x0002, 0, 0, 0x0002, 0, 0, 0x0002, 0, 0, 0x0027, 28, 0x002E, //
            0x002E,
        ];
        let func = |name: &str, s: u32, e: u32| SxFunction {
            name: name.to_owned(),
            hash: 0,
            code_start_word: s,
            code_end_word: e,
        };
        let script = SxScript {
            header: SxHeader {
                version: 0x100A,
                endian_magic: 0x1234_5678,
                file_size: 0,
                source_sx: String::new(),
                sla_name: String::new(),
                code_words: words.len() as u32,
                line_count: 0,
                scope_count: 0,
                table_4c_count: 0,
                table_50_count: 0,
                table_54_count: 0,
                string_count: 1,
                table_58_count: 0,
                func_slot_count: 3,
                table_60_count: 0,
            },
            sections: vec![],
            bytecode: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            scopes: vec![],
            vars: vec![],
            natives: vec![],
            functions: vec![
                func("BlAr", 0, 14),
                func("Play", 14, 28),
                func("SG_StartMotion", 28, 29),
            ],
            strings: vec!["BACKLEFT_ACROSSRIGHT".to_owned()],
            switch_records: vec![],
            bytes_accounted: 0,
        };
        assert_eq!(
            action_start_motions(&script),
            vec![("BlAr".to_owned(), "BACKLEFT_ACROSSRIGHT".to_owned())]
        );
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
            vars: vec![],
            natives: vec![],
            functions: vec![],
            strings: vec![],
            switch_records: vec![],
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

    #[test]
    fn pretty_prints_synthetic_function() {
        use crate::sx::{NativeImport, SxFunction, SxHeader, SxScript, VarSymbol};
        let words: [u16; 8] = [
            0x0004, 0x0000, // push_str 0 ("SWIM")
            0x0002, 0x0000, 0x0040, // push_i32 64
            0x0028, 0x0000, // call_ext StartMotion
            0x002E, // ret
        ];
        let mut bytecode = Vec::new();
        for w in words {
            bytecode.extend_from_slice(&w.to_le_bytes());
        }
        let sx = SxScript {
            header: SxHeader {
                version: 0x100A,
                endian_magic: 0x1234_5678,
                file_size: 0,
                source_sx: String::new(),
                sla_name: String::new(),
                code_words: words.len() as u32,
                line_count: words.len() as u32,
                scope_count: 0,
                table_4c_count: 1,
                table_50_count: 0,
                table_54_count: 1,
                string_count: 1,
                table_58_count: 0,
                func_slot_count: 1,
                table_60_count: 0,
            },
            sections: vec![],
            bytecode,
            scopes: vec![],
            vars: vec![VarSymbol {
                name: "x".to_owned(),
                kind: 0,
                array_len: 1,
                scope: 1,
            }],
            natives: vec![NativeImport {
                name: "StartMotion".to_owned(),
                name_hash: 0,
                reserved: 0,
                stack_delta: -2,
            }],
            functions: vec![SxFunction {
                name: "Init".to_owned(),
                hash: 0,
                code_start_word: 0,
                code_end_word: words.len() as u32,
            }],
            strings: vec!["SWIM".to_owned()],
            switch_records: vec![],
            bytes_accounted: 0,
        };
        let st = analyze_stack(&sx);
        let dis = disassemble(&sx);
        let (lines, clean) = pretty_function(&sx, &dis[0], &st.fn_deltas);
        assert!(clean);
        assert_eq!(lines, vec!["  StartMotion(\"SWIM\", 64);", "  ret;"]);
    }
}
