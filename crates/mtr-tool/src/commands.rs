use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use mtr_formats::ap::ApFile;
use mtr_formats::sx::SxScript;
use mtr_formats::sx_ops::{self, Operand};

use crate::common::{collect_ext, read_file};

fn is_handled(kind_lower: &str) -> bool {
    matches!(
        kind_lower,
        "none" | "sendmsg" | "visibilityon" | "visibilityoff" | "kill"
    )
}

fn prefix_family(prefix_lower: &str) -> String {
    if let Some(rest) = prefix_lower.strip_prefix("event") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return "event<N>".to_owned();
        }
    }
    if let Some(rest) = prefix_lower.strip_prefix("command") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return "command<N>".to_owned();
        }
    }
    if let Some(rest) = prefix_lower.strip_prefix("entrycmd_") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return "entrycmd_<N>".to_owned();
        }
    }
    if let Some(rest) = prefix_lower.strip_prefix("exitcmd_") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return "exitcmd_<N>".to_owned();
        }
    }
    prefix_lower.to_owned()
}

pub fn run(dir: &Path) -> Result<()> {
    let mut ap_files = Vec::new();
    collect_ext(dir, "ap", &mut ap_files)?;
    ap_files.sort();

    let mut sx_files = Vec::new();
    collect_ext(dir, "sx", &mut sx_files)?;
    sx_files.sort();

    // Xref .sx files for ProcessCommand(prefix, ...) and prefix string occurrences.
    let mut proc_cmd_callers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut proc_cmd_scripts: BTreeMap<String, usize> = BTreeMap::new();
    let mut sx_strings_by_lower: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for path in &sx_files {
        let bytes = read_file(path)?;
        let sx = match SxScript::parse(&bytes) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let fname = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        for s in &sx.strings {
            sx_strings_by_lower
                .entry(s.to_ascii_lowercase())
                .or_default()
                .insert(fname.clone());
        }
        let has_proc_cmd = sx
            .natives
            .iter()
            .any(|n| n.name.eq_ignore_ascii_case("ProcessCommand"));
        if !has_proc_cmd {
            continue;
        }
        let funcs = sx_ops::disassemble(&sx);
        let mut call_count = 0usize;
        for f in funcs {
            let Ok(instrs) = f.result else { continue };
            for (idx, ins) in instrs.iter().enumerate() {
                if let Operand::ExtCall(ni) = ins.operand {
                    if sx
                        .natives
                        .get(ni as usize)
                        .is_some_and(|n| n.name.eq_ignore_ascii_case("ProcessCommand"))
                    {
                        call_count += 1;
                        // Look back up to 8 instructions for literal push_str arguments.
                        let back = idx.saturating_sub(8);
                        for prev in &instrs[back..idx] {
                            if let Operand::Str(si) = prev.operand {
                                if let Some(s) = sx.strings.get(si as usize) {
                                    proc_cmd_callers
                                        .entry(s.to_ascii_lowercase())
                                        .or_default()
                                        .insert(format!("{fname}:{}", f.name));
                                }
                            }
                        }
                    }
                }
            }
        }
        if call_count > 0 {
            proc_cmd_scripts.insert(fname, call_count);
        }
    }

    let mut total_blocks = 0usize;
    let mut by_type: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_target: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_family: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_prefix_exact: BTreeMap<String, usize> = BTreeMap::new();
    let mut family_types: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut family_targets: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut type_targets: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut type_extra_keys: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut prefix_objects: BTreeMap<String, usize> = BTreeMap::new();

    for path in &ap_files {
        let text = std::fs::read_to_string(path)?;
        let ap = ApFile::parse(&text)?;
        for sec in &ap.sections {
            let mut seen_top_in_sec = BTreeSet::new();
            // Collect every block prefix ending with `/commandtype` (case-insensitive).
            let mut block_prefixes: Vec<(String, String)> = Vec::new();
            for (k, v) in &sec.entries {
                let kl = k.to_ascii_lowercase();
                if let Some(blk) = kl.strip_suffix("/commandtype") {
                    block_prefixes.push((blk.to_owned(), v.trim().to_owned()));
                }
            }
            for (blk, cmd_type) in &block_prefixes {
                total_blocks += 1;
                let top = blk.split('/').next().unwrap_or(blk);
                let fam = prefix_family(top);
                let kind_l = cmd_type.to_ascii_lowercase();
                let target_key = format!("{blk}/commandtarget");
                let target = sec
                    .entries
                    .iter()
                    .find(|(k, _)| k.to_ascii_lowercase() == target_key)
                    .map(|(_, v)| v.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "(default:self)".to_owned());

                *by_type.entry(kind_l.clone()).or_default() += 1;
                *by_target.entry(target.clone()).or_default() += 1;
                *by_family.entry(fam.clone()).or_default() += 1;
                *by_prefix_exact.entry(top.to_owned()).or_default() += 1;
                *family_types
                    .entry(fam.clone())
                    .or_default()
                    .entry(kind_l.clone())
                    .or_default() += 1;
                *family_targets
                    .entry(fam.clone())
                    .or_default()
                    .entry(target.clone())
                    .or_default() += 1;
                *type_targets
                    .entry(kind_l.clone())
                    .or_default()
                    .entry(target.clone())
                    .or_default() += 1;

                if seen_top_in_sec.insert(fam.clone()) {
                    *prefix_objects.entry(fam).or_default() += 1;
                }

                // Collect non-standard keys under this block prefix for survey.
                let blk_slash = format!("{blk}/");
                for (k, _) in &sec.entries {
                    let kl = k.to_ascii_lowercase();
                    if let Some(rest) = kl.strip_prefix(&blk_slash) {
                        let first_sub = rest.split('/').next().unwrap_or(rest);
                        let is_sub = first_sub.strip_prefix("sub").is_some_and(|n| {
                            !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())
                        });
                        if !is_sub
                            && !matches!(
                                first_sub,
                                "commandtype"
                                    | "commandtarget"
                                    | "instancename"
                                    | "message"
                                    | "data"
                                    | "commanddelayed"
                                    | "commanddelay"
                            )
                        {
                            type_extra_keys
                                .entry(kind_l.clone())
                                .or_default()
                                .insert(rest.to_owned());
                        }
                    }
                }
            }
        }
    }

    let handled_blocks: usize = by_type
        .iter()
        .filter(|(k, _)| is_handled(k))
        .map(|(_, c)| *c)
        .sum();
    let unhandled_blocks = total_blocks - handled_blocks;

    println!(
        ".AP command survey: {} .ap files, {} total blocks (handled={}, unhandled={})",
        ap_files.len(),
        total_blocks,
        handled_blocks,
        unhandled_blocks
    );

    println!("\nBy commandType:");
    let mut types_sorted: Vec<_> = by_type.iter().collect();
    types_sorted.sort_by_key(|x| std::cmp::Reverse(*x.1));
    for (k, count) in types_sorted {
        let status = if is_handled(k) {
            "handled"
        } else {
            "unhandled"
        };
        let targets: Vec<String> = type_targets
            .get(k)
            .map(|m| {
                let mut v: Vec<_> = m.iter().collect();
                v.sort_by_key(|x| std::cmp::Reverse(*x.1));
                v.into_iter().map(|(t, c)| format!("{t}:{c}")).collect()
            })
            .unwrap_or_default();
        let extras: Vec<String> = type_extra_keys
            .get(k)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        println!(
            "  {:<20} {:>5}  [{}]  targets=[{}]  keys=[{}]",
            k,
            count,
            status,
            targets.join(", "),
            extras.join(", ")
        );
    }

    println!("\nBy commandTarget:");
    let mut targets_sorted: Vec<_> = by_target.iter().collect();
    targets_sorted.sort_by_key(|x| std::cmp::Reverse(*x.1));
    for (t, c) in targets_sorted {
        println!("  {:<20} {:>5}", t, c);
    }

    println!("\nBy prefix family (with .sx ProcessCommand / string xref):");
    let mut fams_sorted: Vec<_> = by_family.iter().collect();
    fams_sorted.sort_by_key(|x| std::cmp::Reverse(*x.1));
    for (fam, count) in fams_sorted {
        let objs = prefix_objects.get(fam).copied().unwrap_or(0);
        let types: Vec<String> = family_types
            .get(fam)
            .map(|m| {
                let mut v: Vec<_> = m.iter().collect();
                v.sort_by_key(|x| std::cmp::Reverse(*x.1));
                v.into_iter()
                    .take(6)
                    .map(|(t, c)| format!("{t}:{c}"))
                    .collect()
            })
            .unwrap_or_default();
        let targets: Vec<String> = family_targets
            .get(fam)
            .map(|m| {
                let mut v: Vec<_> = m.iter().collect();
                v.sort_by_key(|x| std::cmp::Reverse(*x.1));
                v.into_iter()
                    .take(4)
                    .map(|(t, c)| format!("{t}:{c}"))
                    .collect()
            })
            .unwrap_or_default();

        // Find matching exact prefixes in proc_cmd_callers / sx_strings_by_lower.
        let sample_key = match fam.as_str() {
            "event<N>" => "event1",
            "command<N>" => "command1",
            "entrycmd_<N>" => "entrycmd_1",
            "exitcmd_<N>" => "exitcmd_1",
            other => other,
        };
        let mut xref_proc: BTreeSet<String> = BTreeSet::new();
        if let Some(s) = proc_cmd_callers.get(sample_key) {
            xref_proc.extend(s.iter().cloned());
        }
        let mut xref_str: BTreeSet<String> = BTreeSet::new();
        if let Some(s) = sx_strings_by_lower.get(sample_key) {
            xref_str.extend(s.iter().cloned());
        }
        println!(
            "  {:<18} {:>5} blocks ({:>4} objs)  types=[{}]  targets=[{}]  sx_proc=[{}]  sx_str=[{}]",
            fam,
            count,
            objs,
            types.join(", "),
            targets.join(", "),
            xref_proc.into_iter().collect::<Vec<_>>().join(", "),
            xref_str.into_iter().collect::<Vec<_>>().join(", "),
        );
    }

    println!(
        "\nScripts calling ProcessCommand ({}):",
        proc_cmd_scripts.len()
    );
    for (fname, count) in &proc_cmd_scripts {
        println!("  {fname}: {count} call sites");
    }

    Ok(())
}
