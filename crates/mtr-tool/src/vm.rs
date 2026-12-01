use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::sx::SxScript;
use mtr_vm::natives::{NativeSig, StubHost};
use mtr_vm::{ExecState, Host, ScriptWorld, Value};

use crate::common::{collect_ext, read_file};

#[derive(Subcommand)]
pub enum VmCmd {
    /// Run one .sx script headlessly with StubHost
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

/// Wraps [`StubHost`] and captures self-routing/messaging calls for delivery in [`ScriptWorld`].
struct LocalMsgHost {
    stub: StubHost,
    pending_routes: Vec<(u32, String, String)>,
    pending_msgs: VecDeque<(Option<u32>, u32, String, Value)>,
}

impl LocalMsgHost {
    fn new(trace: bool) -> Self {
        Self {
            stub: StubHost::new(trace),
            pending_routes: Vec::new(),
            pending_msgs: VecDeque::new(),
        }
    }
}

impl Host for LocalMsgHost {
    fn call_native(
        &mut self,
        caller: u32,
        name: &str,
        args: &[Value],
        sig: &NativeSig,
    ) -> Result<Vec<Value>, String> {
        match name {
            "RouteMessageToFunction" if args.len() >= 2 => {
                self.pending_routes
                    .push((caller, args[0].as_str(), args[1].as_str()));
            }
            "SendMessageToActor" if args.len() >= 3 => {
                let target = match args[0] {
                    Value::Handle(h) => h,
                    _ => args[0].as_i32().max(0) as u32,
                };
                self.pending_msgs.push_back((
                    Some(target),
                    caller,
                    args[1].as_str(),
                    args[2].clone(),
                ));
            }
            "SendMessageToAll" if args.len() >= 2 => {
                self.pending_msgs
                    .push_back((None, caller, args[0].as_str(), args[1].clone()));
            }
            _ => {}
        }
        self.stub.call_native(caller, name, args, sig)
    }
}

fn run_script(
    name: &str,
    sx: &SxScript,
    start_fn: Option<&str>,
    frames: usize,
    host: &mut LocalMsgHost,
) -> (ExecState, Option<mtr_vm::VmFault>, usize, usize) {
    let mut world = ScriptWorld::default();
    let h = world.spawn(name, sx);
    if let Some(fname) = start_fn {
        if let Some(entry) = world.instances[0].function_entry(fname) {
            world.instances[0].start_at(entry, fname, &[]);
        }
    }
    let mut first_fault = None;
    for frame in 0..=frames {
        let dt = if frame == 0 { 0.0 } else { 1.0 / 30.0 };
        let faults = world.step_all(dt, 50_000, host);
        for (inst_h, msg, func) in host.pending_routes.drain(..) {
            if let Some(inst) = world.instances.iter_mut().find(|i| i.self_handle == inst_h) {
                inst.add_route(msg, func);
            }
        }
        while let Some((target, sender, msg, data)) = host.pending_msgs.pop_front() {
            match target {
                Some(t) => world.send_to_actor(t, sender, msg, data),
                None => world.send_to_all(sender, msg, data),
            }
        }
        if first_fault.is_none() && !faults.is_empty() {
            first_fault = faults.into_iter().next();
            break;
        }
        if world.instances[0].state == ExecState::Finished && world.queue.is_empty() {
            break;
        }
        let _ = h;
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
            let mut host = LocalMsgHost::new(trace);
            let name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let (state, fault, approx, steps) =
                run_script(&name, &sx, function.as_deref(), frames, &mut host);
            if trace {
                for line in &host.stub.log {
                    println!("  {line}");
                }
            }
            println!(
                "{name}: state={state:?}, steps={steps}, native_calls={} ({} distinct), approximate_ops={approx}",
                host.stub.total_calls,
                host.stub.calls.len()
            );
            if let Some(f) = fault {
                println!("  FAULT: {f}");
            }
        }
        VmCmd::Scan { dir } => {
            let mut sx_files = Vec::new();
            collect_ext(&dir, "sx", &mut sx_files)?;
            sx_files.sort();

            let mut host = LocalMsgHost::new(false);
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
            println!(
                "natives called: {} ({} distinct), approximate_ops: {approx_total}",
                host.stub.total_calls,
                host.stub.calls.len()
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
