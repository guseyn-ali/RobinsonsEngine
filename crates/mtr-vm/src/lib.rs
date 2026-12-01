//! Cooperative bytecode VM for Meet the Robinsons `.sx` (`SLNG`) scripts.

pub mod natives;
pub mod value;
pub mod world_host;

use std::collections::{BTreeMap, VecDeque};

use mtr_formats::sx::{NativeImport, SxScript};
use mtr_formats::sx_ops::{code_words, opcode_info};
use thiserror::Error;

pub use natives::{Host, StubHost};
pub use value::Value;
pub use world_host::{ActorState, HostAction, ImplKind, WorldHost};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaultKind {
    StackUnderflow { needed: usize, have: usize },
    InvalidJump { target: usize },
    InvalidCall { target: usize },
    InvalidVar { index: u16 },
    InvalidArrayIndex { index: u16, array_idx: i32 },
    InvalidString { index: u16 },
    InvalidNative { index: u16 },
    NativeError { name: String, message: String },
    UnknownOpcode { opcode: u16 },
    TruncatedOpcode { opcode: u16 },
    StepLimitExceeded { steps: usize },
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[error("{script} ({function} @ w{word_offset}): {kind:?}")]
pub struct VmFault {
    pub script: String,
    pub function: String,
    pub word_offset: usize,
    pub kind: FaultKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecState {
    Ready,
    Suspended,
    Finished,
    Faulted,
}

#[derive(Debug, Clone)]
struct CallFrame {
    function: String,
    return_pc: Option<usize>,
}

/// A single running instance of a compiled `.sx` script.
pub struct ScriptInstance {
    pub name: String,
    pub self_handle: u32,
    words: Vec<u16>,
    strings: Vec<String>,
    natives: Vec<NativeImport>,
    func_names: BTreeMap<usize, String>,
    func_by_name: BTreeMap<String, usize>,
    pub routes: BTreeMap<String, String>,
    vars: Vec<Vec<Value>>,
    neg_slots: [Value; 16],
    stack: Vec<Value>,
    frames: Vec<CallFrame>,
    pc: usize,
    wait_remaining: f32,
    pub state: ExecState,
    pub approximate_ops: usize,
    pub steps_executed: usize,
}

impl ScriptInstance {
    /// Creates an instance from a parsed [`SxScript`] without starting execution yet.
    pub fn new(name: impl Into<String>, script: &SxScript, self_handle: u32) -> Self {
        let words = code_words(&script.bytecode);
        let func_names: BTreeMap<usize, String> = script
            .functions
            .iter()
            .map(|f| (f.code_start_word as usize, f.name.clone()))
            .collect();
        let func_by_name: BTreeMap<String, usize> = script
            .functions
            .iter()
            .map(|f| (f.name.clone(), f.code_start_word as usize))
            .collect();
        let vars = script
            .vars
            .iter()
            .map(|v| vec![Value::Int(0); (v.array_len as usize).max(1)])
            .collect();
        Self {
            name: name.into(),
            self_handle,
            words,
            strings: script.strings.clone(),
            natives: script.natives.clone(),
            func_names,
            func_by_name,
            routes: BTreeMap::new(),
            vars,
            neg_slots: std::array::from_fn(|_| Value::Int(0)),
            stack: Vec::new(),
            frames: Vec::new(),
            pc: 0,
            wait_remaining: 0.0,
            state: ExecState::Finished,
            approximate_ops: 0,
            steps_executed: 0,
        }
    }

    pub fn stack(&self) -> &[Value] {
        &self.stack
    }

    pub fn var(&self, idx: usize) -> Option<&Value> {
        self.vars.get(idx).and_then(|v| v.first())
    }

    /// Starts execution at the script's top-level entry (`word 0`).
    pub fn start(&mut self) {
        let name = self
            .func_names
            .get(&0)
            .cloned()
            .unwrap_or_else(|| "<entry_0>".to_owned());
        self.start_at(0, &name, &[]);
    }

    pub fn function_entry(&self, name: &str) -> Option<usize> {
        self.func_by_name.get(name).copied()
    }

    /// Registers a message route (`RouteMessageToFunction(msg, fn_name)`).
    pub fn add_route(&mut self, msg: String, func: String) {
        self.routes.insert(msg, func);
    }

    /// Dispatches a message to a registered route or `Handle_<msg>`, running it synchronously
    /// up to `max_steps`. Does not overwrite the main coroutine's PC/frames if it returns cleanly.
    pub fn dispatch_message(
        &mut self,
        msg: &str,
        data: Value,
        sender: Value,
        max_steps: usize,
        host: &mut dyn Host,
    ) -> Result<bool, VmFault> {
        let target_fn = self.routes.get(msg).cloned().or_else(|| {
            let candidate = format!("Handle_{msg}");
            self.func_by_name
                .contains_key(&candidate)
                .then_some(candidate)
        });
        let Some(fname) = target_fn else {
            return Ok(false);
        };
        let Some(&entry) = self.func_by_name.get(&fname) else {
            return Ok(false);
        };

        let saved_pc = self.pc;
        let saved_state = self.state;
        let saved_wait = self.wait_remaining;
        let saved_stack = std::mem::take(&mut self.stack);
        let saved_frames = std::mem::take(&mut self.frames);

        // Handlers start with `store_var sender; store_var data` (or `data; sender`).
        self.start_at(entry, &fname, &[data, sender]);
        let res = self.step(0.0, max_steps, host);

        self.pc = saved_pc;
        self.state = saved_state;
        self.wait_remaining = saved_wait;
        self.stack = saved_stack;
        self.frames = saved_frames;

        res?;
        Ok(true)
    }

    /// Starts execution at `entry_word` (with optional caller-pushed arguments).
    pub fn start_at(&mut self, entry_word: usize, function_name: &str, args: &[Value]) {
        self.stack.clear();
        self.stack.extend(args.iter().cloned());
        self.frames.clear();
        self.frames.push(CallFrame {
            function: function_name.to_owned(),
            return_pc: None,
        });
        self.pc = entry_word;
        self.wait_remaining = 0.0;
        self.state = ExecState::Ready;
    }

    fn current_fn(&self) -> String {
        self.frames
            .last()
            .map_or_else(|| "<none>".to_owned(), |f| f.function.clone())
    }

    fn fault(&mut self, pc: usize, kind: FaultKind) -> VmFault {
        self.state = ExecState::Faulted;
        VmFault {
            script: self.name.clone(),
            function: self.current_fn(),
            word_offset: pc,
            kind,
        }
    }

    fn pop(&mut self, pc: usize) -> Result<Value, VmFault> {
        self.stack
            .pop()
            .ok_or_else(|| self.fault(pc, FaultKind::StackUnderflow { needed: 1, have: 0 }))
    }

    fn peek(&mut self, pc: usize) -> Result<Value, VmFault> {
        self.stack
            .last()
            .cloned()
            .ok_or_else(|| self.fault(pc, FaultKind::StackUnderflow { needed: 1, have: 0 }))
    }

    fn read_var(&mut self, pc: usize, w: u16, arr_idx: usize) -> Result<Value, VmFault> {
        let signed = w as i16;
        if signed < 0 {
            let slot = (-signed - 1) as usize;
            return self
                .neg_slots
                .get(slot)
                .cloned()
                .ok_or_else(|| self.fault(pc, FaultKind::InvalidVar { index: w }));
        }
        let Some(arr) = self.vars.get(w as usize) else {
            return Err(self.fault(pc, FaultKind::InvalidVar { index: w }));
        };
        arr.get(arr_idx).cloned().ok_or_else(|| {
            self.fault(
                pc,
                FaultKind::InvalidArrayIndex {
                    index: w,
                    array_idx: arr_idx as i32,
                },
            )
        })
    }

    fn write_var(&mut self, pc: usize, w: u16, arr_idx: usize, val: Value) -> Result<(), VmFault> {
        let signed = w as i16;
        if signed < 0 {
            let slot = (-signed - 1) as usize;
            let Some(slot_ref) = self.neg_slots.get_mut(slot) else {
                return Err(self.fault(pc, FaultKind::InvalidVar { index: w }));
            };
            *slot_ref = val;
            return Ok(());
        }
        let Some(arr) = self.vars.get_mut(w as usize) else {
            return Err(self.fault(pc, FaultKind::InvalidVar { index: w }));
        };
        let Some(slot_ref) = arr.get_mut(arr_idx) else {
            return Err(self.fault(
                pc,
                FaultKind::InvalidArrayIndex {
                    index: w,
                    array_idx: arr_idx as i32,
                },
            ));
        };
        *slot_ref = val;
        Ok(())
    }

    /// Advances the coroutine by `dt` seconds, executing at most `max_steps` instructions.
    pub fn step(
        &mut self,
        dt: f32,
        max_steps: usize,
        host: &mut dyn Host,
    ) -> Result<ExecState, VmFault> {
        if matches!(self.state, ExecState::Finished | ExecState::Faulted) {
            return Ok(self.state);
        }
        if self.state == ExecState::Suspended {
            self.wait_remaining -= dt;
            if self.wait_remaining > 0.0 {
                return Ok(ExecState::Suspended);
            }
            self.wait_remaining = 0.0;
            self.state = ExecState::Ready;
        }

        let mut steps = 0usize;
        while self.state == ExecState::Ready {
            if self.pc >= self.words.len() {
                self.state = ExecState::Finished;
                break;
            }
            if steps >= max_steps {
                return Err(self.fault(self.pc, FaultKind::StepLimitExceeded { steps }));
            }
            let pc = self.pc;
            let op = self.words[pc];
            let Some(info) = opcode_info(op) else {
                return Err(self.fault(pc, FaultKind::UnknownOpcode { opcode: op }));
            };
            if pc + info.len_words > self.words.len() {
                return Err(self.fault(pc, FaultKind::TruncatedOpcode { opcode: op }));
            }
            let w1 = if info.len_words >= 2 {
                self.words[pc + 1]
            } else {
                0
            };
            let w2 = if info.len_words >= 3 {
                self.words[pc + 2]
            } else {
                0
            };
            let next_pc = pc + info.len_words;
            self.pc = next_pc;
            steps += 1;
            self.steps_executed += 1;

            match op {
                0x0000 => {
                    let v = self.read_var(pc, w1, 0)?;
                    self.stack.push(v);
                }
                0x0001 => {
                    let idx = self.pop(pc)?.as_i32();
                    if idx < 0 {
                        return Err(self.fault(
                            pc,
                            FaultKind::InvalidArrayIndex {
                                index: w1,
                                array_idx: idx,
                            },
                        ));
                    }
                    let v = self.read_var(pc, w1, idx as usize)?;
                    self.stack.push(v);
                }
                0x0002 => {
                    let bits = ((w1 as u32) << 16) | (w2 as u32);
                    self.stack.push(Value::Int(bits as i32));
                }
                0x0003 => {
                    let bits = ((w1 as u32) << 16) | (w2 as u32);
                    self.stack.push(Value::Float(f32::from_bits(bits)));
                }
                0x0004 => {
                    let Some(s) = self.strings.get(w1 as usize).cloned() else {
                        return Err(self.fault(pc, FaultKind::InvalidString { index: w1 }));
                    };
                    self.stack.push(Value::Str(s));
                }
                0x0005 => {
                    let _ = self.pop(pc)?;
                }
                0x0006 => {
                    let v = self.pop(pc)?;
                    self.write_var(pc, w1, 0, v)?;
                }
                0x0007 => {
                    self.approximate_ops += 1;
                    let v = self.pop(pc)?;
                    self.write_var(pc, w1, 0, v)?;
                }
                0x0008 => {
                    let idx = self.pop(pc)?.as_i32();
                    let val = self.pop(pc)?;
                    if idx < 0 {
                        return Err(self.fault(
                            pc,
                            FaultKind::InvalidArrayIndex {
                                index: w1,
                                array_idx: idx,
                            },
                        ));
                    }
                    self.write_var(pc, w1, idx as usize, val.clone())?;
                    self.stack.push(val);
                }
                0x0009 => {
                    let v = self.peek(pc)?;
                    self.stack.push(v);
                }
                0x000A => {
                    self.approximate_ops += 1;
                    let _ = self.pop(pc)?;
                }
                0x000B => {
                    self.stack.push(Value::Handle(self.self_handle));
                }
                0x000C..=0x0016 => {
                    let rhs = self.pop(pc)?;
                    let lhs = self.pop(pc)?;
                    let res = eval_binary(op, &lhs, &rhs);
                    self.stack.push(res);
                }
                0x0017 => {
                    let x = self.pop(pc)?;
                    let res = match x {
                        Value::Float(v) => Value::Float(-v),
                        other => Value::Int(-other.as_i32()),
                    };
                    self.stack.push(res);
                }
                0x0018 => {
                    let x = self.pop(pc)?;
                    self.stack.push(Value::Float(x.as_f32()));
                }
                0x0019 => {
                    let rhs = self.pop(pc)?.as_i32();
                    let lhs = self.pop(pc)?.as_i32();
                    self.stack
                        .push(Value::Int(lhs.wrapping_shl(rhs as u32 & 31)));
                }
                0x001B => {
                    let x = self.pop(pc)?;
                    self.stack.push(Value::Int(i32::from(x.as_bool())));
                }
                0x001C | 0x001D => {
                    let x = self.pop(pc)?;
                    self.stack.push(Value::Int(i32::from(!x.as_bool())));
                }
                0x001E => {
                    let rhs = self.pop(pc)?.as_i32();
                    let lhs = self.pop(pc)?.as_i32();
                    self.stack.push(Value::Int(lhs & rhs));
                }
                0x001F => {
                    let rhs = self.pop(pc)?.as_i32();
                    let lhs = self.pop(pc)?.as_i32();
                    self.stack.push(Value::Int(lhs | rhs));
                }
                0x0020 => {
                    let rhs = self.pop(pc)?.as_i32();
                    let lhs = self.pop(pc)?.as_i32();
                    self.stack.push(Value::Int(lhs ^ rhs));
                }
                0x0021 => {
                    self.approximate_ops += 1;
                    let x = self.pop(pc)?;
                    self.stack.push(x);
                }
                0x0022 => {
                    let c = self.pop(pc)?;
                    if c.as_bool() {
                        self.jump_to(pc, w1 as usize)?;
                    }
                }
                0x0023 => {
                    let c = self.pop(pc)?;
                    if !c.as_bool() {
                        self.jump_to(pc, w1 as usize)?;
                    }
                }
                0x0024 => {
                    let c = self.peek(pc)?;
                    if c.as_bool() {
                        self.jump_to(pc, w1 as usize)?;
                    } else {
                        self.stack.pop();
                    }
                }
                0x0025 => {
                    let c = self.peek(pc)?;
                    if !c.as_bool() {
                        self.jump_to(pc, w1 as usize)?;
                    } else {
                        self.stack.pop();
                    }
                }
                0x0026 => {
                    self.jump_to(pc, w1 as usize)?;
                }
                0x0027 => {
                    let target = w1 as usize;
                    if target >= self.words.len() {
                        return Err(self.fault(pc, FaultKind::InvalidCall { target }));
                    }
                    let fname = self
                        .func_names
                        .get(&target)
                        .cloned()
                        .unwrap_or_else(|| format!("fn_w{target}"));
                    self.frames.push(CallFrame {
                        function: fname,
                        return_pc: Some(next_pc),
                    });
                    self.pc = target;
                }
                0x0028 => {
                    let Some(nat) = self.natives.get(w1 as usize).cloned() else {
                        return Err(self.fault(pc, FaultKind::InvalidNative { index: w1 }));
                    };
                    let sig = natives::signature(&nat.name, nat.stack_delta);
                    let arity = match sig.arity {
                        Some(n) => n,
                        None => self.pop(pc)?.as_i32().max(0) as usize,
                    };
                    let mut args = Vec::with_capacity(arity);
                    for _ in 0..arity {
                        args.push(self.pop(pc)?);
                    }
                    args.reverse();
                    let results = host
                        .call_native(self.self_handle, &nat.name, &args, &sig)
                        .map_err(|message| {
                            self.fault(
                                pc,
                                FaultKind::NativeError {
                                    name: nat.name.clone(),
                                    message,
                                },
                            )
                        })?;
                    self.stack.extend(results);
                }
                0x0029 | 0x002E => {
                    let frame = self.frames.pop();
                    match frame.and_then(|f| f.return_pc) {
                        Some(ret_pc) => self.pc = ret_pc,
                        None => self.state = ExecState::Finished,
                    }
                }
                0x002A => {
                    self.approximate_ops += 1;
                    let _ = self.pop(pc)?;
                }
                0x002B | 0x002C | 0x002D | 0x0031 => {
                    self.approximate_ops += 1;
                }
                0x002F => {
                    let dur = self.pop(pc)?.as_f32();
                    self.wait_remaining = dur.max(0.0);
                }
                0x0030 => {
                    let argc = self.pop(pc)?.as_i32().max(0) as usize;
                    for _ in 0..argc {
                        let _ = self.pop(pc)?;
                    }
                }
                0x0032 => {
                    self.state = ExecState::Suspended;
                }
                _ => return Err(self.fault(pc, FaultKind::UnknownOpcode { opcode: op })),
            }
        }
        Ok(self.state)
    }

    fn jump_to(&mut self, pc: usize, target: usize) -> Result<(), VmFault> {
        if target > self.words.len() {
            return Err(self.fault(pc, FaultKind::InvalidJump { target }));
        }
        self.pc = target;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct QueuedMessage {
    /// `None` = broadcast to all instances (`SendMessageToAll`).
    pub target: Option<u32>,
    pub sender: u32,
    pub msg: String,
    pub data: Value,
}

/// Manages a collection of script instances and a shared message queue.
#[derive(Default)]
pub struct ScriptWorld {
    pub instances: Vec<ScriptInstance>,
    pub queue: VecDeque<QueuedMessage>,
    pub messages_delivered: usize,
}

impl ScriptWorld {
    pub fn spawn(&mut self, name: impl Into<String>, script: &SxScript) -> u32 {
        let handle = (self.instances.len() + 1) as u32;
        let mut inst = ScriptInstance::new(name, script, handle);
        inst.start();
        self.instances.push(inst);
        handle
    }

    pub fn send_to_actor(&mut self, target: u32, sender: u32, msg: String, data: Value) {
        self.queue.push_back(QueuedMessage {
            target: Some(target),
            sender,
            msg,
            data,
        });
    }

    pub fn send_to_all(&mut self, sender: u32, msg: String, data: Value) {
        self.queue.push_back(QueuedMessage {
            target: None,
            sender,
            msg,
            data,
        });
    }

    /// Steps all instances by `dt` and delivers any queued messages.
    pub fn step_all(&mut self, dt: f32, max_steps: usize, host: &mut dyn Host) -> Vec<VmFault> {
        let mut faults = Vec::new();
        for inst in &mut self.instances {
            if let Err(f) = inst.step(dt, max_steps, host) {
                faults.push(f);
            }
        }
        while let Some(m) = self.queue.pop_front() {
            for inst in &mut self.instances {
                if m.target.is_none_or(|t| t == inst.self_handle) {
                    match inst.dispatch_message(
                        &m.msg,
                        m.data.clone(),
                        Value::Handle(m.sender),
                        max_steps,
                        host,
                    ) {
                        Ok(true) => self.messages_delivered += 1,
                        Ok(false) => {}
                        Err(f) => faults.push(f),
                    }
                }
            }
        }
        faults
    }
}

fn eval_binary(op: u16, lhs: &Value, rhs: &Value) -> Value {
    let is_float = matches!(lhs, Value::Float(_)) || matches!(rhs, Value::Float(_));
    if matches!(lhs, Value::Str(_)) || matches!(rhs, Value::Str(_)) {
        let a = lhs.as_str();
        let b = rhs.as_str();
        return match op {
            0x000C => Value::Int(i32::from(a < b)),
            0x000D => Value::Int(i32::from(a > b)),
            0x000E => Value::Int(i32::from(a <= b)),
            0x000F => Value::Int(i32::from(a >= b)),
            0x0010 => Value::Int(i32::from(a == b)),
            0x0011 => Value::Int(i32::from(a != b)),
            0x0012 => Value::Str(format!("{a}{b}")),
            _ => Value::Int(0),
        };
    }
    if is_float {
        let a = lhs.as_f32();
        let b = rhs.as_f32();
        return match op {
            0x000C => Value::Int(i32::from(a < b)),
            0x000D => Value::Int(i32::from(a > b)),
            0x000E => Value::Int(i32::from(a <= b)),
            0x000F => Value::Int(i32::from(a >= b)),
            0x0010 => Value::Int(i32::from((a - b).abs() < 1e-6)),
            0x0011 => Value::Int(i32::from((a - b).abs() >= 1e-6)),
            0x0012 => Value::Float(a + b),
            0x0013 => Value::Float(a - b),
            0x0014 => Value::Float(a * b),
            0x0015 => Value::Float(if b != 0.0 { a / b } else { 0.0 }),
            _ => Value::Float(0.0),
        };
    }
    let a = lhs.as_i32();
    let b = rhs.as_i32();
    match op {
        0x000C => Value::Int(i32::from(a < b)),
        0x000D => Value::Int(i32::from(a > b)),
        0x000E => Value::Int(i32::from(a <= b)),
        0x000F => Value::Int(i32::from(a >= b)),
        0x0010 => Value::Int(i32::from(a == b)),
        0x0011 => Value::Int(i32::from(a != b)),
        0x0012 => Value::Int(a.wrapping_add(b)),
        0x0013 => Value::Int(a.wrapping_sub(b)),
        0x0014 => Value::Int(a.wrapping_mul(b)),
        0x0015 => Value::Int(if b != 0 { a.wrapping_div(b) } else { 0 }),
        0x0016 => Value::Int(if b != 0 { a.wrapping_rem(b) } else { 0 }),
        _ => Value::Int(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtr_formats::sx::{SxFunction, SxHeader, VarSymbol};

    fn make_script(words: &[u16], vars: Vec<VarSymbol>) -> SxScript {
        let mut bytecode = Vec::new();
        for w in words {
            bytecode.extend_from_slice(&w.to_le_bytes());
        }
        SxScript {
            header: SxHeader {
                version: 0x100A,
                endian_magic: 0x1234_5678,
                file_size: 0,
                source_sx: String::new(),
                sla_name: String::new(),
                code_words: words.len() as u32,
                line_count: words.len() as u32,
                scope_count: 0,
                table_4c_count: vars.len() as u32,
                table_50_count: 0,
                table_54_count: 0,
                string_count: 0,
                table_58_count: 0,
                func_slot_count: 1,
                table_60_count: 0,
            },
            sections: vec![],
            bytecode,
            scopes: vec![],
            vars,
            natives: vec![],
            functions: vec![SxFunction {
                name: "Main".to_owned(),
                hash: 0,
                code_start_word: 0,
                code_end_word: words.len() as u32,
            }],
            strings: vec![],
            bytes_accounted: 0,
        }
    }

    fn var(name: &str) -> VarSymbol {
        VarSymbol {
            name: name.to_owned(),
            kind: 0,
            array_len: 1,
            scope: 1,
        }
    }

    #[test]
    fn executes_loop_and_arithmetic() {
        // sum = 0; i = 0; while (i < 5) { sum += i; i += 1; }
        let words = [
            0x0002, 0x0000, 0x0000, // w0: push 0
            0x0006, 0x0000, // w3: store sum
            0x0002, 0x0000, 0x0000, // w5: push 0
            0x0006, 0x0001, // w8: store i
            // loop (w10):
            0x0000, 0x0001, // w10: load i
            0x0002, 0x0000, 0x0005, // w12: push 5
            0x000C, // w15: lt
            0x0023, 29, // w16: jz end
            0x0000, 0x0000, // w18: load sum
            0x0000, 0x0001, // w20: load i
            0x0012, // w22: add
            0x0006, 0x0000, // w23: store sum
            0x0000, 0x0001, // w25: load i
            0x0002, 0x0000, 0x0001, // w27: push 1
            0x0012, // w30? wait w27+3=30! Let's fix jz target!
            0x0006, 0x0001, // w31: store i
            0x0026, 10,     // w33: jmp w10
            0x002E, // w35: ret
        ];
        let mut words = words;
        words[17] = 35;
        let sx = make_script(&words, vec![var("sum"), var("i")]);
        let mut vm = ScriptInstance::new("test.sx", &sx, 1);
        let mut host = StubHost::default();
        vm.start_at(0, "Main", &[]);
        assert_eq!(
            vm.step(0.0, 10_000, &mut host).unwrap(),
            ExecState::Finished
        );
        assert_eq!(vm.var(0), Some(&Value::Int(10)));
        assert_eq!(vm.var(1), Some(&Value::Int(5)));
    }

    #[test]
    fn executes_wait_yield_and_call() {
        // w0: push_i32 2; call w7; wait(0.5); yield; ret
        // w7 (double): store_var x; load_var x; push_i32 2; mul; store_var res; ret
        let words = [
            0x0002, 0x0000, 0x0003, // w0: push 3
            0x0027, 11, // w3: call w11
            0x0003, 0x3F00, 0x0000, // w5: push_f32 0.5
            0x002F, // w8: wait
            0x0032, // w9: yield
            0x002E, // w10: ret
            // fn double (w11):
            0x0006, 0x0000, // w11: store x
            0x0000, 0x0000, // w13: load x
            0x0002, 0x0000, 0x0002, // w15: push 2
            0x0014, // w18: mul
            0x0006, 0x0001, // w19: store res
            0x0029, // w21: return
        ];
        let sx = make_script(&words, vec![var("x"), var("res")]);
        let mut vm = ScriptInstance::new("test.sx", &sx, 1);
        let mut host = StubHost::default();
        vm.start_at(0, "Main", &[]);
        assert_eq!(vm.step(0.0, 1000, &mut host).unwrap(), ExecState::Suspended);
        assert_eq!(vm.var(1), Some(&Value::Int(6)));
        assert_eq!(
            vm.step(0.25, 1000, &mut host).unwrap(),
            ExecState::Suspended
        );
        assert_eq!(vm.step(0.30, 1000, &mut host).unwrap(), ExecState::Finished);
    }

    #[test]
    fn faults_cleanly_on_underflow_bad_jump_and_bad_var() {
        let mut host = StubHost::default();
        let sx1 = make_script(&[0x0005], vec![]);
        let mut vm1 = ScriptInstance::new("a.sx", &sx1, 1);
        vm1.start_at(0, "Main", &[]);
        assert!(matches!(
            vm1.step(0.0, 10, &mut host).unwrap_err().kind,
            FaultKind::StackUnderflow { .. }
        ));

        let sx2 = make_script(&[0x0026, 999], vec![]);
        let mut vm2 = ScriptInstance::new("b.sx", &sx2, 1);
        vm2.start_at(0, "Main", &[]);
        assert!(matches!(
            vm2.step(0.0, 10, &mut host).unwrap_err().kind,
            FaultKind::InvalidJump { target: 999 }
        ));

        let sx3 = make_script(&[0x0000, 42], vec![]);
        let mut vm3 = ScriptInstance::new("c.sx", &sx3, 1);
        vm3.start_at(0, "Main", &[]);
        assert!(matches!(
            vm3.step(0.0, 10, &mut host).unwrap_err().kind,
            FaultKind::InvalidVar { index: 42 }
        ));
    }

    #[test]
    fn invokes_stub_host_for_native_calls() {
        use mtr_formats::sx::NativeImport;
        let mut sx = make_script(
            &[
                0x0002, 0x0000, 0x0001, // push 1
                0x0002, 0x0000, 0x0002, // push 2
                0x0028, 0x0000, // call_ext GetRandomInt (delta -1 -> arity 2, ret 1)
                0x0006, 0x0000, // store var 0
                0x002E, // ret
            ],
            vec![var("r")],
        );
        sx.natives.push(NativeImport {
            name: "GetRandomInt".to_owned(),
            name_hash: 0,
            reserved: 0,
            stack_delta: -1,
        });
        let mut vm = ScriptInstance::new("nat.sx", &sx, 1);
        let mut host = StubHost::new(true);
        vm.start_at(0, "Main", &[]);
        assert_eq!(vm.step(0.0, 100, &mut host).unwrap(), ExecState::Finished);
        assert_eq!(host.calls.get("GetRandomInt"), Some(&1));
        assert_eq!(host.log, vec!["[0x1] GetRandomInt(1, 2)"]);
    }

    #[test]
    fn dispatches_messages_to_handler_in_world() {
        // w0: ret
        // w1 (Handle_Go): store_var sender(1); store_var data(0); return
        let words = [
            0x002E, // w0: ret
            0x0006, 0x0001, // w1: store sender
            0x0006, 0x0000, // w3: store data
            0x0029, // w5: return
        ];
        let mut sx = make_script(&words, vec![var("data"), var("sender")]);
        sx.functions = vec![SxFunction {
            name: "Handle_Go".to_owned(),
            hash: 0,
            code_start_word: 1,
            code_end_word: words.len() as u32,
        }];
        let mut world = ScriptWorld::default();
        let h = world.spawn("test.sx", &sx);
        world.send_to_actor(h, 99, "Go".to_owned(), Value::Int(77));
        let mut host = StubHost::default();
        let faults = world.step_all(0.0, 100, &mut host);
        assert!(faults.is_empty());
        assert_eq!(world.instances[0].var(0), Some(&Value::Int(77)));
        assert_eq!(world.instances[0].var(1), Some(&Value::Handle(99)));
    }
}
