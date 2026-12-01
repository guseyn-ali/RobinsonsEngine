use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::sx::SxScript;
use mtr_vm::natives::NativeSig;
use mtr_vm::{ExecState, Host, ScriptWorld, Value, WorldHost};

use crate::common::{collect_ext, read_file};

#[derive(Subcommand)]
pub enum VmCmd {
    /// Run one .sx script headlessly with WorldHost
    Run {
        file: PathBuf,
        /// Start at this function name instead of word 0
        #[arg(long)]
        function: Option<String>,
        /// Number of 1/30s frames to step
        #[arg(long, default_value_t = 600)]
        frames: usize,
        /// Print every native call
        #[arg(long)]
        trace: bool,
    },
    /// Run all .sx scripts under a directory for 600 frames and report faults
    Scan { dir: PathBuf },
}

struct TraceWorldHost {
    inner: WorldHost,
    trace: bool,
    log: Vec<String>,
}

impl TraceWorldHost {
    fn new(trace: bool) -> Self {
        Self {
            inner: WorldHost::new("a1_robinson"),
            trace,
            log: Vec::new(),
        }
    }
}

impl Host for TraceWorldHost {
    fn call_native(
        &mut self,
        caller: u32,
        name: &str,
        args: &[Value],
        sig: &NativeSig,
    ) -> Result<Vec<Value>, String> {
        if self.trace {
            let arg_list: Vec<String> = args.iter().map(|v| format!("{v}")).collect();
            self.log
                .push(format!("[{caller:#x}] {name}({})", arg_list.join(", ")));
        }
        self.inner.call_native(caller, name, args, sig)
    }
}

fn run_script(
    name: &str,
    sx: &SxScript,
    start_fn: Option<&str>,
    frames: usize,
    host: &mut TraceWorldHost,
) -> (ExecState, Option<mtr_vm::VmFault>, usize, usize) {
    let mut world = ScriptWorld::default();
    let h = world.spawn(name, sx);
    host.inner.register_actor(h, name, [0.0, 0.0, 0.0]);
    if let Some(fname) = start_fn {
        if let Some(entry) = world.instances[0].function_entry(fname) {
            world.instances[0].start_at(entry, fname, &[]);
        }
    }
    let mut first_fault = None;
    for frame in 0..=frames {
        let dt = if frame == 0 { 0.0 } else { 1.0 / 30.0 };
        host.inner.advance(dt);
        let faults = world.step_all(dt, 50_000, host);
        let _actions = host.inner.apply_to_world(&mut world);
        if first_fault.is_none() && !faults.is_empty() {
            first_fault = faults.into_iter().next();
            break;
        }
        if world.instances[0].state == ExecState::Finished && world.queue.is_empty() {
            break;
        }
    }
    let inst = &world.instances[0];
    (
        inst.state,
        first_fault,
        inst.approximate_ops,
        inst.steps_executed,
    )
}

pub fn run(cmd: VmCmd) -> Result<()> {
    match cmd {
        VmCmd::Run {
            file,
            function,
            frames,
            trace,
        } => {
            let bytes = read_file(&file)?;
            let sx = SxScript::parse(&bytes)?;
            let mut host = TraceWorldHost::new(trace);
            let name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let (state, fault, approx, steps) =
                run_script(&name, &sx, function.as_deref(), frames, &mut host);
            if trace {
                for line in &host.log {
                    println!("  {line}");
                }
            }
            let (real, stub, unknown) = host.inner.coverage();
            let total = real + stub + unknown;
            println!(
                "{name}: state={state:?}, steps={steps}, native_calls={total} ({} distinct, real={real}, stub={stub}, unknown={unknown}), approximate_ops={approx}",
                host.inner.calls_by_name.len()
            );
            if let Some(f) = fault {
                println!("  FAULT: {f}");
            }
        }
        VmCmd::Scan { dir } => {
            let mut sx_files = Vec::new();
            collect_ext(&dir, "sx", &mut sx_files)?;
            sx_files.sort();

            let mut host = TraceWorldHost::new(false);
            let (mut finished, mut suspended, mut faulted) = (0usize, 0usize, 0usize);
            let mut approx_total = 0usize;
            let mut fault_kinds: BTreeMap<String, usize> = BTreeMap::new();
            let mut faults_list = Vec::new();

            for f in &sx_files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                let sx = SxScript::parse(&bytes)?;
                let (state, fault, approx, _) = run_script(&rel, &sx, None, 600, &mut host);
                approx_total += approx;
                match state {
                    ExecState::Finished | ExecState::Ready => finished += 1,
                    ExecState::Suspended => suspended += 1,
                    ExecState::Faulted => {
                        faulted += 1;
                        if let Some(flt) = fault {
                            let tag = match &flt.kind {
                                mtr_vm::FaultKind::StackUnderflow { .. } => "StackUnderflow",
                                mtr_vm::FaultKind::InvalidJump { .. } => "InvalidJump",
                                mtr_vm::FaultKind::InvalidCall { .. } => "InvalidCall",
                                mtr_vm::FaultKind::InvalidVar { .. } => "InvalidVar",
                                mtr_vm::FaultKind::InvalidArrayIndex { .. } => "InvalidArrayIndex",
                                mtr_vm::FaultKind::InvalidString { .. } => "InvalidString",
                                mtr_vm::FaultKind::InvalidNative { .. } => "InvalidNative",
                                mtr_vm::FaultKind::NativeError { .. } => "NativeError",
                                mtr_vm::FaultKind::UnknownOpcode { .. } => "UnknownOpcode",
                                mtr_vm::FaultKind::TruncatedOpcode { .. } => "TruncatedOpcode",
                                mtr_vm::FaultKind::StepLimitExceeded { .. } => "StepLimitExceeded",
                            };
                            *fault_kinds.entry(tag.to_owned()).or_default() += 1;
                            faults_list.push(flt.to_string());
                        }
                    }
                }
            }
            let clean = finished + suspended;
            println!(
                "{} scripts: {clean} clean ({finished} finished, {suspended} running), {faulted} problems",
                sx_files.len()
            );
            let (real, stub, unknown) = host.inner.coverage();
            let total = real + stub + unknown;
            println!(
                "natives called: {total} ({} distinct; real={real}, stub={stub}, unknown={unknown}), approximate_ops: {approx_total}",
                host.inner.calls_by_name.len()
            );
            if !fault_kinds.is_empty() {
                println!(
                    "faults by kind: {}",
                    fault_kinds
                        .iter()
                        .map(|(k, n)| format!("{k}:{n}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            for f in faults_list.iter().take(20) {
                println!("  FAULT {f}");
            }
        }
    }
    Ok(())
}
