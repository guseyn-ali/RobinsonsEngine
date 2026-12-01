//! Level actor-property files: `<level>.AP` (plain-text INI sections per placed object).
//!
//! ```text
//! [NodeOrObjectName]
//! class=actor | triggerbox | compActor | compactor | occluder | StartPos | ...
//! ai=walkintrigger.sx
//! ai/activeMessage=MR_WalkinTrigger3_on
//! ai/offMessage=MR_WalkinTrigger3_off
//! ...
//! ```

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ApError {
    #[error("key=value line {line} appeared before any [section] header")]
    KeyBeforeSection { line: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApSection {
    pub name: String,
    pub entries: Vec<(String, String)>,
}

impl ApSection {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// Returns the `ai=<script>.sx` filename if present and non-empty.
    pub fn script(&self) -> Option<&str> {
        self.get("ai").map(str::trim).filter(|s| !s.is_empty())
    }

    pub fn class(&self) -> Option<&str> {
        self.get("class").map(str::trim).filter(|s| !s.is_empty())
    }

    /// Iterates `(param_name, value)` for `ai/<param_name>=<value>` entries.
    pub fn ai_params(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().filter_map(|(k, v)| {
            k.strip_prefix("ai/")
                .or_else(|| k.strip_prefix("ai\\"))
                .map(|sub| (sub, v.as_str()))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApFile {
    pub sections: Vec<ApSection>,
}

impl ApFile {
    pub fn parse(text: &str) -> Result<Self, ApError> {
        let mut sections: Vec<ApSection> = Vec::new();
        for (idx, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with("//") || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
                sections.push(ApSection {
                    name: line[1..line.len() - 1].to_owned(),
                    entries: Vec::new(),
                });
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let Some(sec) = sections.last_mut() else {
                    return Err(ApError::KeyBeforeSection { line: idx + 1 });
                };
                sec.entries.push((k.trim().to_owned(), v.trim().to_owned()));
            }
        }
        Ok(Self { sections })
    }

    pub fn section(&self, name: &str) -> Option<&ApSection> {
        self.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_scripts_and_ai_params() {
        let src = "\
[Start_Position]
class=StartPos
character=class=wilbur; model_name=avatars/wilbur_low

[MR_WalkinTrigger3]
class=triggerbox
ai=walkintrigger.sx
ai/activeMessage=MR_WalkinTrigger3_on
ai/offMessage=MR_WalkinTrigger3_off
";
        let ap = ApFile::parse(src).unwrap();
        assert_eq!(ap.sections.len(), 2);
        let trig = ap.section("mr_walkintrigger3").unwrap();
        assert_eq!(trig.class(), Some("triggerbox"));
        assert_eq!(trig.script(), Some("walkintrigger.sx"));
        let params: Vec<_> = trig.ai_params().collect();
        assert_eq!(
            params,
            vec![
                ("activeMessage", "MR_WalkinTrigger3_on"),
                ("offMessage", "MR_WalkinTrigger3_off"),
            ]
        );
    }

    #[test]
    fn rejects_key_before_section() {
        assert!(matches!(
            ApFile::parse("ai=foo.sx\n"),
            Err(ApError::KeyBeforeSection { line: 1 })
        ));
    }
}
