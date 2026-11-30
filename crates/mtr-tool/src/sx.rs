use std::collections::BTreeSet;
use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use mtr_formats::anim::parse_action_names;
use mtr_formats::dbl::Dbl;
use mtr_formats::light::{parse_lights, parse_locators, LIGHT_CHUNK, LOCATOR_CHUNK};
use mtr_formats::node::parse_nodes;
use mtr_formats::sx::SxScript;

use crate::common::{collect_dbls, collect_ext, read_file};

const NODES_CHUNK: u16 = 0x60;
const ACTION_NAMES_CHUNK: u16 = 0x102;

#[derive(Subcommand)]
pub enum SxCmd {
    /// Inspect a compiled .sx script container
    List { file: PathBuf },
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
        SxCmd::Scan { dir } => {
            let mut sx_files = Vec::new();
            collect_ext(&dir, "sx", &mut sx_files)?;
            sx_files.sort();

            let (mut total_bytes, mut accounted_bytes) = (0usize, 0usize);
            let (mut total_funcs, mut total_strings, mut total_scopes, mut total_code_bytes) =
                (0usize, 0usize, 0usize, 0usize);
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
                        for s in sx.strings {
                            if !s.is_empty() {
                                script_strings.insert(s);
                            }
                        }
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
