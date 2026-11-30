use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use mtr_formats::hog::Hog;

use crate::HogCmd;

fn open_hog(path: &Path) -> Result<Hog<BufReader<File>>> {
    let f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    Hog::open(BufReader::new(f)).with_context(|| format!("parsing {}", path.display()))
}

/// Turns an archive entry name into a relative path that cannot escape `out`.
fn safe_relative(name: &str) -> Result<PathBuf> {
    let p = PathBuf::from(name.replace('\\', "/"));
    if p.components().any(|c| !matches!(c, Component::Normal(_))) {
        bail!("refusing unsafe entry name {name:?}");
    }
    Ok(p)
}

pub fn run(cmd: HogCmd) -> Result<()> {
    match cmd {
        HogCmd::List { archive } => {
            let hog = open_hog(&archive)?;
            let h = &hog.header;
            println!(
                "{}: {} files, alignment {:#x}, hashes {:08x}/{:08x}",
                archive.display(),
                hog.entries.len(),
                h.alignment,
                h.hash_0c,
                h.hash_18
            );
            for e in &hog.entries {
                println!(
                    "{:>10}  {:#010x}  {:08x}  {}",
                    e.size, e.offset, e.hash, e.name
                );
            }
        }
        HogCmd::Extract {
            archive,
            out,
            names,
        } => {
            let mut hog = open_hog(&archive)?;
            let wanted: Vec<_> = hog
                .entries
                .iter()
                .filter(|e| {
                    names.is_empty() || names.iter().any(|n| n.eq_ignore_ascii_case(&e.name))
                })
                .cloned()
                .collect();
            if wanted.is_empty() {
                bail!("no matching entries");
            }
            for e in &wanted {
                let dest = out.join(safe_relative(&e.name)?);
                if let Some(dir) = dest.parent() {
                    fs::create_dir_all(dir)?;
                }
                fs::write(&dest, hog.read(e)?)
                    .with_context(|| format!("writing {}", dest.display()))?;
            }
            println!("extracted {} files to {}", wanted.len(), out.display());
        }
    }
    Ok(())
}
