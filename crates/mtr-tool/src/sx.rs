use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::anim::parse_action_names;
use mtr_formats::dbl::Dbl;
use mtr_formats::light::{parse_lights, parse_locators, LIGHT_CHUNK, LOCATOR_CHUNK};
use mtr_formats::node::parse_nodes;
use mtr_formats::sx::SxScript;
use mtr_formats::sx_ops::{analyze_stack, disassemble, pretty_function, Operand};

use crate::common::{collect_dbls, collect_ext, read_file};

const NODES_CHUNK: u16 = 0x60;
const ACTION_NAMES_CHUNK: u16 = 0x102;

#[derive(Subcommand)]
pub enum SxCmd {
    /// Inspect a compiled .sx script container
    List { file: PathBuf },
    /// Disassemble functions in a .sx script
    Disasm {
        file: PathBuf,
        /// Only show functions whose name contains this text
        #[arg(long)]
        function: Option<String>,
        /// Fold stack expressions into readable statements
        #[arg(long)]
        pretty: bool,
    },
    /// List every native engine function called across .sx scripts
    Natives { dir: PathBuf },
    /// Find every script and function that mentions a given string
    Xref { dir: PathBuf, name: String },
    /// Parse every .sx script under a directory and cross-check string names
    Scan { dir: PathBuf },
}

pub fn run(cmd: SxCmd) -> Result<()> {
    match cmd {
        SxCmd::List { file } => {
            let bytes = read_file(&file)?;
            let sx = SxScript::parse(&bytes)?;
            let h = &sx.header;
            println!(
                "{}: SLNG v{:#x}, {} bytes ({} accounted), {} code words ({} B), {} scopes, {} functions, {} strings",
                file.display(),
                h.version,
                h.file_size,
                sx.bytes_accounted,
                h.code_words,
                sx.bytecode.len(),
                sx.scopes.len(),
                sx.functions.len(),
                sx.strings.len()
            );
            println!("source: {}", h.source_sx);
            println!("sla:    {}", h.sla_name);
            println!("\nsections:");
            for s in &sx.sections {
                println!(
                    "  {:<15}  {:#08x}..{:#08x}  ({:>7} B)",
                    s.name,
                    s.start,
                    s.end,
                    s.len()
                );
            }
            println!("\nfunctions ({}):", sx.functions.len());
            for (i, f) in sx.functions.iter().enumerate() {
                let (b0, b1) = f.byte_range();
                println!(
                    "  {i:>3}  {:<36}  hash {:08x}  words {:>4}..{:<4}  ({:>5} B)",
                    f.name,
                    f.hash,
                    f.code_start_word,
                    f.code_end_word,
                    b1 - b0
                );
            }
        }
        SxCmd::Disasm {
            file,
            function,
            pretty,
        } => {
            let bytes = read_file(&file)?;
            let sx = SxScript::parse(&bytes)?;
            let st = if pretty {
                Some(analyze_stack(&sx))
            } else {
                None
            };
            let func_at: BTreeMap<u16, &str> = sx
                .functions
                .iter()
                .map(|f| (f.code_start_word as u16, f.name.as_str()))
                .collect();
            for fd in disassemble(&sx) {
                if let Some(filter) = &function {
                    if !fd.name.contains(filter.as_str()) {
                        continue;
                    }
                }
                println!(
                    "fn {} (words {}..{}, {} B):",
                    fd.name,
                    fd.start_word,
                    fd.end_word,
                    (fd.end_word - fd.start_word) * 2
                );
                if let Some(st) = &st {
                    let (lines, _) = pretty_function(&sx, &fd, &st.fn_deltas);
                    for l in lines {
                        println!("{l}");
                    }
                    continue;
                }
                match fd.result {
                    Ok(instrs) => {
                        for ins in instrs {
                            let raw_str: String = ins
                                .raw
                                .iter()
                                .map(|w| format!("{w:04x}"))
                                .collect::<Vec<_>>()
                                .join(" ");
                            let op_str = match ins.operand {
                                Operand::None => String::new(),
                                Operand::I32(v) => format!("{v}"),
                                Operand::F32(v) => format!("{v}"),
                                Operand::Str(idx) => {
                                    let s = sx
                                        .strings
                                        .get(idx as usize)
                                        .map_or("<oob>", String::as_str);
                                    format!("#{idx} {s:?}")
                                }
                                Operand::Jump(t) => {
                                    if let Some(fname) = func_at.get(&t) {
                                        format!("w{t} ({fname})")
                                    } else {
                                        format!("w{t}")
                                    }
                                }
                                Operand::Call(t) => {
                                    let fname = func_at.get(&t).copied().unwrap_or("?");
                                    format!("w{t} ({fname})")
                                }
                                Operand::ExtCall(idx) => {
                                    let name = sx
                                        .natives
                                        .get(idx as usize)
                                        .map_or("<oob>", |n| n.name.as_str());
                                    format!("{name} (#{idx})")
                                }
                                Operand::Word(w) => {
                                    if matches!(
                                        ins.opcode,
                                        0x0000 | 0x0001 | 0x0006 | 0x0007 | 0x0008 | 0x002A
                                    ) {
                                        let signed = w as i16;
                                        if signed < 0 {
                                            format!("slot_{signed}")
                                        } else if let Some(v) = sx.vars.get(w as usize) {
                                            format!("{} (#{w})", v.name)
                                        } else {
                                            format!("{w:#x} (<oob>)")
                                        }
                                    } else {
                                        format!("{w:#x}")
                                    }
                                }
                            };
                            println!(
                                "  {:<5}  {:<14}  {:<10}  {op_str}",
                                format!("w{}", ins.word_offset),
                                raw_str,
                                ins.name
                            );
                        }
                    }
                    Err(e) => println!("  DECODE ERROR: {e}"),
                }
            }
        }
        SxCmd::Natives { dir } => {
            let mut sx_files = Vec::new();
            collect_ext(&dir, "sx", &mut sx_files)?;
            sx_files.sort();
            struct NativeStat {
                calls: usize,
                scripts: BTreeSet<String>,
                deltas: BTreeSet<i32>,
                popped: usize,
                used: usize,
            }
            let mut stats: BTreeMap<String, NativeStat> = BTreeMap::new();
            for f in &sx_files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                let sx = SxScript::parse(&bytes)?;
                for fd in disassemble(&sx) {
                    if let Ok(instrs) = fd.result {
                        for (idx_i, ins) in instrs.iter().enumerate() {
                            if let Operand::ExtCall(idx) = ins.operand {
                                if let Some(nat) = sx.natives.get(idx as usize) {
                                    let entry =
                                        stats.entry(nat.name.clone()).or_insert(NativeStat {
                                            calls: 0,
                                            scripts: BTreeSet::new(),
                                            deltas: BTreeSet::new(),
                                            popped: 0,
                                            used: 0,
                                        });
                                    entry.calls += 1;
                                    entry.scripts.insert(rel.clone());
                                    entry.deltas.insert(nat.stack_delta);
                                    if let Some(next) = instrs.get(idx_i + 1) {
                                        if next.opcode == 0x0005 {
                                            entry.popped += 1;
                                        } else if matches!(next.opcode, 0x0006..=0x000A | 0x000C..=0x0025 | 0x002A)
                                        {
                                            entry.used += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let mut rows: Vec<_> = stats.into_iter().collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r.1.calls));
            let multi = rows.iter().filter(|(_, s)| s.deltas.len() > 1).count();
            println!(
                "{} distinct natives called ({multi} with varying stack_delta):",
                rows.len()
            );
            for (name, s) in rows {
                let delta = *s.deltas.iter().next().unwrap_or(&0);
                let (arity_str, ret_str) = if delta == 0x1000 {
                    ("var".to_string(), "1".to_string())
                } else if delta >= 2 {
                    // Vector3-returning natives push 3 words (or `delta` if 0-arg).
                    let ret = if s.used > 0 && delta == 2 { 3 } else { delta };
                    let arity = ret - delta;
                    (arity.to_string(), ret.to_string())
                } else {
                    let ret = i32::from(s.popped > 0 || s.used > 0 || delta > 0);
                    let arity = ret - delta;
                    (arity.to_string(), ret.to_string())
                };
                println!(
                    "  {calls:>5} calls  {scripts:>3} scripts  arity {arity_str:>3}  ret {ret_str}  delta {delta:+4}  {name}",
                    calls = s.calls,
                    scripts = s.scripts.len(),
                );
            }
        }
        SxCmd::Xref { dir, name } => {
            let mut sx_files = Vec::new();
            collect_ext(&dir, "sx", &mut sx_files)?;
            sx_files.sort();
            let needle = name.to_lowercase();
            let mut hits = 0usize;
            for f in &sx_files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                let sx = SxScript::parse(&bytes)?;
                let mut matched_fns = Vec::new();
                for fd in disassemble(&sx) {
                    if let Ok(instrs) = fd.result {
                        let mut found = Vec::new();
                        if fd.name.to_lowercase().contains(&needle) {
                            found.push(format!("fn:{}", fd.name));
                        }
                        for ins in instrs {
                            match ins.operand {
                                Operand::Str(idx) => {
                                    if let Some(s) = sx.strings.get(idx as usize) {
                                        if s.to_lowercase().contains(&needle) {
                                            found.push(s.clone());
                                        }
                                    }
                                }
                                Operand::ExtCall(idx) => {
                                    if let Some(nat) = sx.natives.get(idx as usize) {
                                        if nat.name.to_lowercase().contains(&needle) {
                                            found.push(format!("call {}", nat.name));
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        if !found.is_empty() {
                            found.sort();
                            found.dedup();
                            matched_fns.push((fd.name, found));
                        }
                    }
                }
                if !matched_fns.is_empty() {
                    hits += matched_fns.len();
                    println!("{rel}:");
                    for (fname, strs) in matched_fns {
                        println!("  fn {fname}: {}", strs.join(", "));
                    }
                } else if sx
                    .strings
                    .iter()
                    .any(|s| s.to_lowercase().contains(&needle))
                {
                    println!("{rel}: (in string table only)");
                }
            }
            println!("{hits} function matches for {name:?}");
        }
        SxCmd::Scan { dir } => {
            let mut sx_files = Vec::new();
            collect_ext(&dir, "sx", &mut sx_files)?;
            sx_files.sort();

            let (mut total_bytes, mut accounted_bytes) = (0usize, 0usize);
            let (mut total_funcs, mut total_strings, mut total_scopes, mut total_code_bytes) =
                (0usize, 0usize, 0usize, 0usize);
            let (mut fn_ranges_total, mut fn_ranges_ok) = (0usize, 0usize);
            let (mut jumps_total, mut jumps_in_fn, mut jumps_in_script) = (0usize, 0usize, 0usize);
            let (mut strs_total, mut strs_ok) = (0usize, 0usize);
            let (mut exts_total, mut exts_ok) = (0usize, 0usize);
            let (mut vars_total, mut vars_ok, mut vars_neg) = (0usize, 0usize, 0usize);
            let (mut stack_ok, mut stack_total) = (0usize, 0usize);
            let (mut pretty_ok, mut pretty_total) = (0usize, 0usize);
            let mut native_deltas: BTreeMap<String, BTreeSet<i32>> = BTreeMap::new();
            let (mut words_total, mut words_once) = (0usize, 0usize);
            let mut op_hist: BTreeMap<u16, (&'static str, usize)> = BTreeMap::new();
            let mut script_strings: BTreeSet<String> = BTreeSet::new();
            let mut problems = Vec::new();

            for f in &sx_files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                total_bytes += bytes.len();
                match SxScript::parse(&bytes) {
                    Ok(sx) => {
                        accounted_bytes += sx.bytes_accounted;
                        total_funcs += sx.functions.len();
                        total_strings += sx.strings.len();
                        total_scopes += sx.scopes.len();
                        total_code_bytes += sx.bytecode.len();
                        for s in &sx.strings {
                            if !s.is_empty() {
                                script_strings.insert(s.clone());
                            }
                        }

                        // Stage 1 bytecode checks (a-d).
                        let total_w = sx.header.code_words as usize;
                        words_total += total_w;
                        let mut word_hits = vec![0u32; total_w];
                        let dis = disassemble(&sx);
                        let st = analyze_stack(&sx);
                        stack_ok += st.consistent;
                        stack_total += st.total;
                        for fd in &dis {
                            pretty_total += 1;
                            let (_, clean) = pretty_function(&sx, fd, &st.fn_deltas);
                            if clean {
                                pretty_ok += 1;
                            }
                        }
                        let mut all_starts = BTreeSet::new();
                        let mut per_fn = Vec::new();
                        for fd in dis {
                            fn_ranges_total += 1;
                            match fd.result {
                                Ok(instrs) => {
                                    fn_ranges_ok += 1;
                                    let mut fn_starts = BTreeSet::new();
                                    for ins in &instrs {
                                        fn_starts.insert(ins.word_offset);
                                        all_starts.insert(ins.word_offset);
                                        let entry =
                                            op_hist.entry(ins.opcode).or_insert((ins.name, 0));
                                        entry.1 += 1;
                                        for k in 0..ins.raw.len() {
                                            if let Some(slot) =
                                                word_hits.get_mut(ins.word_offset + k)
                                            {
                                                *slot += 1;
                                            }
                                        }
                                        match ins.operand {
                                            Operand::Str(idx) => {
                                                strs_total += 1;
                                                if (idx as usize) < sx.strings.len() {
                                                    strs_ok += 1;
                                                } else {
                                                    problems.push(format!(
                                                        "{rel} {}: str #{idx} >= {}",
                                                        fd.name,
                                                        sx.strings.len()
                                                    ));
                                                }
                                            }
                                            Operand::ExtCall(idx) => {
                                                exts_total += 1;
                                                match sx.natives.get(idx as usize) {
                                                    Some(n) if !n.name.is_empty() => {
                                                        exts_ok += 1;
                                                        native_deltas
                                                            .entry(n.name.clone())
                                                            .or_default()
                                                            .insert(n.stack_delta);
                                                    }
                                                    _ => problems.push(format!(
                                                        "{rel} {}: ext #{idx} >= {}",
                                                        fd.name,
                                                        sx.natives.len()
                                                    )),
                                                }
                                            }
                                            Operand::Word(w)
                                                if matches!(
                                                    ins.opcode,
                                                    0x0000
                                                        | 0x0001
                                                        | 0x0006
                                                        | 0x0007
                                                        | 0x0008
                                                        | 0x002A
                                                ) =>
                                            {
                                                vars_total += 1;
                                                if (w as i16) < 0 {
                                                    vars_ok += 1;
                                                    vars_neg += 1;
                                                } else if (w as usize) < sx.vars.len() {
                                                    vars_ok += 1;
                                                } else {
                                                    problems.push(format!(
                                                        "{rel} {}: var #{w} >= {}",
                                                        fd.name,
                                                        sx.vars.len()
                                                    ));
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                    per_fn.push((fd.name, fd.end_word, fn_starts, instrs));
                                }
                                Err(e) => problems.push(format!("{rel} {}: {e}", fd.name)),
                            }
                        }
                        for (fname, fend, fn_starts, instrs) in per_fn {
                            for ins in instrs {
                                if let Operand::Jump(t) = ins.operand {
                                    jumps_total += 1;
                                    let tu = t as usize;
                                    if fn_starts.contains(&tu) {
                                        jumps_in_fn += 1;
                                        jumps_in_script += 1;
                                    } else if all_starts.contains(&tu) || tu == fend {
                                        jumps_in_script += 1;
                                    } else {
                                        problems.push(format!(
                                            "{rel} {fname} w{}: jump target w{t} not on instruction start",
                                            ins.word_offset
                                        ));
                                    }
                                }
                            }
                        }
                        words_once += word_hits.iter().filter(|&&c| c == 1).count();
                    }
                    Err(e) => problems.push(format!("{rel}: {e}")),
                }
            }

            // Cross-check script strings against world nodes, lights, locators, and anim actions.
            let mut dbl_files = Vec::new();
            collect_dbls(&dir, &mut dbl_files)?;
            let (mut node_names, mut light_names, mut locator_names) =
                (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
            for f in &dbl_files {
                let bytes = read_file(f)?;
                let Ok(dbl) = Dbl::parse(&bytes) else {
                    continue;
                };
                for c in &dbl.chunks {
                    match c.kind {
                        NODES_CHUNK => {
                            if let Ok(nodes) = parse_nodes(c.data) {
                                node_names.extend(nodes.into_iter().map(|n| n.name));
                            }
                        }
                        LIGHT_CHUNK => {
                            if let Ok(lights) = parse_lights(c.data) {
                                light_names.extend(lights.into_iter().map(|l| l.name));
                            }
                        }
                        LOCATOR_CHUNK => {
                            if let Ok(locs) = parse_locators(c.data) {
                                locator_names.extend(locs.into_iter().map(|l| l.name));
                            }
                        }
                        _ => {}
                    }
                }
            }

            let mut mdb_files = Vec::new();
            collect_ext(&dir, "mdb", &mut mdb_files)?;
            let mut action_names = BTreeSet::new();
            for f in &mdb_files {
                let bytes = read_file(f)?;
                let Ok(dbl) = Dbl::parse(&bytes) else {
                    continue;
                };
                for c in dbl.chunks.iter().filter(|c| c.kind == ACTION_NAMES_CHUNK) {
                    if let Ok(actions) = parse_action_names(c.data) {
                        action_names.extend(actions.into_iter().map(|(_, n)| n));
                    }
                }
            }

            let node_hits = script_strings.intersection(&node_names).count();
            let action_hits = script_strings.intersection(&action_names).count();
            let light_hits = script_strings.intersection(&light_names).count();
            let locator_hits = script_strings.intersection(&locator_names).count();

            println!(
                "{} .sx files, {accounted_bytes}/{total_bytes} bytes accounted for, {total_funcs} functions, {total_scopes} scopes, {total_strings} strings ({} unique), {total_code_bytes} bytecode bytes, {} problems",
                sx_files.len(),
                script_strings.len(),
                problems.len()
            );
            let same_arity = native_deltas.values().filter(|s| s.len() == 1).count();
            println!(
                "decode: {fn_ranges_ok}/{fn_ranges_total} ranges, {words_once}/{words_total} words covered once, {strs_ok}/{strs_total} string operands valid, {exts_ok}/{exts_total} call_ext resolved ({same_arity}/{} natives consistent arity), vars: {vars_ok}/{vars_total} valid ({vars_neg} negative slots), stack: {stack_ok}/{stack_total} consistent, pretty: {pretty_ok}/{pretty_total} clean, jumps: {jumps_in_script}/{jumps_total} valid in script ({jumps_in_fn} within same function)",
                native_deltas.len()
            );
            println!(
                "opcodes ({} distinct): {}",
                op_hist.len(),
                op_hist
                    .iter()
                    .map(|(op, (name, n))| format!("{op:#04x}({name}):{n}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            println!(
                "name cross-check: {node_hits}/{} scene nodes, {action_hits}/{} anim actions, {light_hits}/{} lights, {locator_hits}/{} locators",
                node_names.len(),
                action_names.len(),
                light_names.len(),
                locator_names.len()
            );
            for p in problems.iter().take(20) {
                println!("  PROBLEM {p}");
            }
        }
    }
    Ok(())
}
