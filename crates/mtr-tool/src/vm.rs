use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use mtr_formats::ap::ApFile;
use mtr_formats::dbl::Dbl;
use mtr_formats::node::parse_nodes;
use mtr_formats::sx::SxScript;
use mtr_vm::natives::NativeSig;
use mtr_vm::{ExecState, Host, ScriptWorld, Value, VmFault, WorldHost};

use crate::common::{collect_dbls, collect_ext, read_file};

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
    /// Run a whole level (level script + avatar + all <level>.AP object scripts) headlessly
    Level {
        file: PathBuf,
        /// Number of 1/30s frames to step
        #[arg(long, default_value_t = 900)]
        frames: usize,
        /// Print every native call
        #[arg(long)]
        trace: bool,
        /// Skip loading <level>.AP parameters (to measure baseline ParmGet hit rate)
        #[arg(long)]
        no_ap_params: bool,
        /// Print top unimplemented (unknown) natives by call count
        #[arg(long)]
        unknowns: bool,
    },
    /// Run all .sx scripts and all 27 levels headlessly and report faults
    Scan { dir: PathBuf },
    /// Survey all .AP command blocks and cross-reference with .sx scripts
    Commands { dir: PathBuf },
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

            // Per-level whole-world scan across all 27 levels (<level>.DBL + <level>.AP).
            let mut dbl_files = Vec::new();
            collect_dbls(&dir, &mut dbl_files)?;
            dbl_files.sort();
            let mut level_files = Vec::new();
            for d in dbl_files {
                if d.with_extension("AP").exists() {
                    level_files.push(d);
                }
            }

            let mut sx_cache: HashMap<PathBuf, SxScript> = HashMap::new();
            let mut total_instances = 0usize;
            let mut total_level_faults = 0usize;
            let mut total_msgs = 0usize;
            let mut total_real = 0usize;
            let mut total_stub = 0usize;
            let mut total_unk = 0usize;
            let mut total_parm_hits = 0usize;
            let mut total_parm_misses = 0usize;
            let mut level_fault_samples = Vec::new();

            println!("levels ({}):", level_files.len());
            for lf in &level_files {
                let stats = run_level(lf, &dir, 900, false, true, &mut sx_cache)?;
                total_instances += stats.instances;
                total_level_faults += stats.faults.len();
                total_msgs += stats.messages_delivered;
                total_real += stats.real;
                total_stub += stats.stub;
                total_unk += stats.unknown;
                total_parm_hits += stats.parm_hits;
                total_parm_misses += stats.parm_misses;
                println!(
                    "  {:28} {:3} inst, {:4} msgs, real={:6} stub={:5} unk={:6}, parm={}/{}, {} faults",
                    stats.name,
                    stats.instances,
                    stats.messages_delivered,
                    stats.real,
                    stats.stub,
                    stats.unknown,
                    stats.parm_hits,
                    stats.parm_hits + stats.parm_misses,
                    stats.faults.len()
                );
                for flt in stats.faults.iter().take(3) {
                    level_fault_samples.push(format!("{}: {flt}", stats.name));
                }
            }
            println!(
                "levels summary: {} levels, {total_instances} instances, {total_msgs} msgs, natives real={total_real} stub={total_stub} unknown={total_unk}, parm={total_parm_hits}/{}, {total_level_faults} problems",
                level_files.len(),
                total_parm_hits + total_parm_misses
            );
            for flt in level_fault_samples.iter().take(20) {
                println!("  LEVEL_FAULT {flt}");
            }
        }
        VmCmd::Level {
            file,
            frames,
            trace,
            no_ap_params,
            unknowns,
        } => {
            let root = find_game_root(&file)
                .with_context(|| format!("finding game root above {}", file.display()))?;
            let mut sx_cache = HashMap::new();
            let stats = run_level(&file, &root, frames, trace, !no_ap_params, &mut sx_cache)?;
            for line in &stats.trace_log {
                println!("  {line}");
            }
            let total = stats.real + stats.stub + stats.unknown;
            println!(
                "{}: {} instances, {frames} frames, {} msgs, {} native calls (real={}, stub={}, unknown={}), parm={}/{}, {} faults",
                stats.name,
                stats.instances,
                stats.messages_delivered,
                total,
                stats.real,
                stats.stub,
                stats.unknown,
                stats.parm_hits,
                stats.parm_hits + stats.parm_misses,
                stats.faults.len()
            );
            if unknowns {
                for (name, count) in stats.top_unknowns.iter().take(40) {
                    println!("  UNK {count:7}  {name}");
                }
            }
            for f in stats.faults.iter().take(20) {
                println!("  FAULT {f}");
            }
        }
        VmCmd::Commands { dir } => {
            crate::commands::run(&dir)?;
        }
    }
    Ok(())
}

struct LevelRunStats {
    name: String,
    instances: usize,
    messages_delivered: usize,
    real: usize,
    stub: usize,
    unknown: usize,
    parm_hits: usize,
    parm_misses: usize,
    faults: Vec<VmFault>,
    trace_log: Vec<String>,
    top_unknowns: Vec<(String, usize)>,
}

fn find_game_root(file: &Path) -> Option<PathBuf> {
    let abs = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let mut cur = abs.parent();
    while let Some(dir) = cur {
        if dir.join("data/scripts").is_dir() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

fn load_cached_sx<'a>(
    path: &Path,
    cache: &'a mut HashMap<PathBuf, SxScript>,
) -> Result<&'a SxScript> {
    if !cache.contains_key(path) {
        let bytes = read_file(path)?;
        let sx = SxScript::parse(&bytes)?;
        cache.insert(path.to_path_buf(), sx);
    }
    Ok(&cache[path])
}

fn find_script_case_insensitive(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let lower = name.to_ascii_lowercase();
    let entries = std::fs::read_dir(dir).ok()?;
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().to_ascii_lowercase() == lower {
            return Some(e.path());
        }
    }
    None
}

fn run_level(
    dbl_path: &Path,
    game_root: &Path,
    frames: usize,
    trace: bool,
    load_ap_params: bool,
    sx_cache: &mut HashMap<PathBuf, SxScript>,
) -> Result<LevelRunStats> {
    let stem = dbl_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let ap_path = dbl_path.with_extension("AP");
    let ap_text = std::fs::read_to_string(&ap_path)
        .with_context(|| format!("reading {}", ap_path.display()))?;
    let ap = ApFile::parse(&ap_text)?;

    let dbl_bytes = read_file(dbl_path)?;
    let dbl = Dbl::parse(&dbl_bytes)?;
    let nodes = dbl
        .chunks
        .iter()
        .find(|c| c.kind == 0x60)
        .map(|c| parse_nodes(c.data))
        .transpose()?
        .unwrap_or_default();

    let mut node_pos: HashMap<String, [f32; 3]> = HashMap::new();
    for n in &nodes {
        let t = n.transform[3];
        node_pos.insert(n.name.to_ascii_lowercase(), [t[0], t[1], t[2]]);
    }

    let mut world = ScriptWorld::default();
    let mut host = TraceWorldHost::new(trace);
    host.inner.world_name = stem.clone();
    let splines: Vec<_> = dbl
        .chunks
        .iter()
        .filter(|c| c.kind == 0x0210)
        .filter_map(|c| mtr_formats::campath::parse_splines_chunk(c.trimmed()).ok())
        .flatten()
        .collect();
    host.inner.load_paths(splines);
    let scripts_dir = game_root.join("data/scripts");

    // 1. Level script (<stem>.sx)
    if let Some(p) = find_script_case_insensitive(&scripts_dir, &format!("{stem}.sx")) {
        let sx = load_cached_sx(&p, sx_cache)?;
        let h = world.spawn(&stem, sx);
        host.inner.register_actor(h, &stem, [0.0; 3]);
    }

    // 2. Player avatar script (data/avatars/wilbur.sx)
    let avatar_path = game_root.join("data/avatars/wilbur.sx");
    if avatar_path.is_file() {
        let sx = load_cached_sx(&avatar_path, sx_cache)?;
        let pos = node_pos.get("start_position").copied().unwrap_or([0.0; 3]);
        let h = world.spawn("player", sx);
        host.inner.register_actor(h, "player", pos);
        host.inner.set_avatar(h);
    }

    // 3. All placed objects with `ai=<script>.sx` in <level>.AP
    for sec in &ap.sections {
        let Some(script_name) = sec.script() else {
            continue;
        };
        let Some(p) = find_script_case_insensitive(&scripts_dir, script_name) else {
            continue;
        };
        let sx = load_cached_sx(&p, sx_cache)?;
        let pos = node_pos
            .get(&sec.name.to_ascii_lowercase())
            .copied()
            .unwrap_or([0.0; 3]);
        let h = world.spawn(&sec.name, sx);
        host.inner.register_actor(h, &sec.name, pos);
        if load_ap_params {
            host.inner.load_ap_section(h, &sec.entries);
        }
    }

    // 4. Register remaining 0x60 nodes as non-scripted actors for FindActorByInstanceName.
    let mut next_static = 100_000u32;
    for n in &nodes {
        let key = n.name.to_ascii_lowercase();
        if !host.inner.name_to_handle.contains_key(&key) {
            let t = n.transform[3];
            host.inner
                .register_actor(next_static, &n.name, [t[0], t[1], t[2]]);
            next_static += 1;
        }
    }

    // 5. Objects without a script still carry engine components (interactables, `.AP` command
    //    blocks); load them and run `initialcmd` blocks, as the viewer does.
    if load_ap_params {
        for sec in ap.sections.iter().filter(|s| s.script().is_none()) {
            let key = sec.name.to_ascii_lowercase();
            let h = match host.inner.name_to_handle.get(&key) {
                Some(&h) => h,
                None => {
                    host.inner.register_actor(next_static, &sec.name, [0.0; 3]);
                    next_static += 1;
                    next_static - 1
                }
            };
            host.inner.load_ap_section(h, &sec.entries);
        }
        host.inner.run_initial_commands();
    }

    let mut faults = Vec::new();
    for frame in 0..=frames {
        let dt = if frame == 0 { 0.0 } else { 1.0 / 30.0 };
        host.inner.advance(dt);
        let step_faults = world.step_all(dt, 50_000, &mut host);
        faults.extend(step_faults);
        let _actions = host.inner.apply_to_world(&mut world);
    }

    let (real, stub, unknown) = host.inner.coverage();
    let mut top_unknowns: Vec<(String, usize)> = host
        .inner
        .calls_by_name
        .iter()
        .filter(|(_, (kind, _))| *kind == mtr_vm::ImplKind::Unknown)
        .map(|(n, (_, c))| (n.clone(), *c))
        .collect();
    top_unknowns.sort_by_key(|item| std::cmp::Reverse(item.1));
    Ok(LevelRunStats {
        name: stem,
        instances: world.instances.len(),
        messages_delivered: world.messages_delivered,
        real,
        stub,
        unknown,
        parm_hits: host.inner.parm_hits,
        parm_misses: host.inner.parm_misses,
        faults,
        trace_log: host.log,
        top_unknowns,
    })
}
