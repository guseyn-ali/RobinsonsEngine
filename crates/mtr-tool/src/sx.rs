use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::anim::parse_action_names;
use mtr_formats::dbl::Dbl;
use mtr_formats::light::{parse_lights, parse_locators, LIGHT_CHUNK, LOCATOR_CHUNK};
use mtr_formats::node::parse_nodes;
use mtr_formats::sx::SxScript;
use mtr_formats::sx_ops::{analyze_stack, disassemble, Operand};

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
    },
    /// List every native engine function called across .sx scripts
    Natives { dir: PathBuf },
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
        SxCmd::Disasm { file, function } => {
            let bytes = read_file(&file)?;
            let sx = SxScript::parse(&bytes)?;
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
                                Operand::Word(w) => format!("{w:#x}"),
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
            let mut stats: BTreeMap<String, (usize, BTreeSet<String>, BTreeSet<i32>)> =
                BTreeMap::new();
            for f in &sx_files {
                let rel = f.strip_prefix(&dir).unwrap_or(f).display().to_string();
                let bytes = read_file(f)?;
                let sx = SxScript::parse(&bytes)?;
                for fd in disassemble(&sx) {
                    if let Ok(instrs) = fd.result {
                        for ins in instrs {
                            if let Operand::ExtCall(idx) = ins.operand {
                                if let Some(nat) = sx.natives.get(idx as usize) {
                                    let entry = stats.entry(nat.name.clone()).or_default();
                                    entry.0 += 1;
                                    entry.1.insert(rel.clone());
                                    entry.2.insert(nat.stack_delta);
                                }
                            }
                        }
                    }
                }
            }
            let mut rows: Vec<_> = stats.into_iter().collect();
            rows.sort_by_key(|r| std::cmp::Reverse(r.1 .0));
            println!("{} distinct natives called:", rows.len());
            for (name, (calls, scripts, deltas)) in rows {
                let d_str: Vec<String> = deltas.iter().map(|d| format!("{d:+}")).collect();
                println!(
                    "  {calls:>5} calls  {:>3} scripts  delta [{}]  {name}",
                    scripts.len(),
                    d_str.join(",")
                );
            }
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
            let (mut stack_ok, mut stack_total) = (0usize, 0usize);
            let mut distinct_natives: BTreeSet<String> = BTreeSet::new();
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
                                                        distinct_natives.insert(n.name.clone());
                                                    }
                                                    _ => problems.push(format!(
                                                        "{rel} {}: ext #{idx} >= {}",
                                                        fd.name,
                                                        sx.natives.len()
                                                    )),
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
                        let st = analyze_stack(&sx);
                        stack_ok += st.consistent;
                        stack_total += st.total;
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
            println!(
                "decode: {fn_ranges_ok}/{fn_ranges_total} ranges, {words_once}/{words_total} words covered once, {strs_ok}/{strs_total} string operands valid, {exts_ok}/{exts_total} call_ext resolved ({} distinct natives), stack: {stack_ok}/{stack_total} consistent, jumps: {jumps_in_script}/{jumps_total} valid in script ({jumps_in_fn} within same function)",
                distinct_natives.len()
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
