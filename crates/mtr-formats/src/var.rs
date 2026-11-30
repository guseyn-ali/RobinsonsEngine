//! `.var` settings files next to each level (`scene.var`, `tonemapping.var`,
//! `LightBloom.var`): plain text, `context <name>` … `key value` lines … `end`, with `#`
//! comments. Keys are matched without regard to case; numbers may be written `1.` or `.75`.

use std::collections::BTreeMap;

#[derive(Debug, Default, Clone)]
pub struct VarFile {
    /// Context name -> lower-case key -> raw value.
    pub contexts: BTreeMap<String, BTreeMap<String, String>>,
}

impl VarFile {
    pub fn parse(text: &str) -> Self {
        let mut out = VarFile::default();
        let mut current: Option<String> = None;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut words = line.split_whitespace();
            let key = words.next().unwrap_or("");
            let value = words.collect::<Vec<_>>().join(" ");
            match key.to_ascii_lowercase().as_str() {
                "context" => {
                    let name = value.to_ascii_lowercase();
                    out.contexts.entry(name.clone()).or_default();
                    current = Some(name);
                }
                "end" => current = None,
                k => {
                    if let Some(c) = &current {
                        out.contexts.get_mut(c).unwrap().insert(k.to_string(), value);
                    }
                }
            }
        }
        out
    }

    pub fn get(&self, context: &str, key: &str) -> Option<&str> {
        self.contexts
            .get(&context.to_ascii_lowercase())?
            .get(&key.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn number(&self, context: &str, key: &str) -> Option<f32> {
        self.get(context, key)?.parse().ok()
    }

    /// `True`/`False` or a number (non-zero is true).
    pub fn flag(&self, context: &str, key: &str) -> Option<bool> {
        let v = self.get(context, key)?;
        match v.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            n => n.parse::<f32>().ok().map(|n| n != 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::VarFile;

    #[test]
    fn reads_contexts_keys_and_numbers() {
        let v = VarFile::parse(
            "# comment\r\ncontext scene\r\n\r\nforceClear True\r\nclearColorR 70\r\nfogDensity 1.\r\nend\r\n\
             context tonemapping\r\nMiddleGrayKey .75\r\nBloomAmount 1.0 \r\nend\r\n",
        );
        assert_eq!(v.flag("scene", "forceclear"), Some(true));
        assert_eq!(v.number("scene", "clearColorR"), Some(70.0));
        assert_eq!(v.number("scene", "fogDensity"), Some(1.0));
        assert_eq!(v.number("TONEMAPPING", "middlegraykey"), Some(0.75));
        assert_eq!(v.number("tonemapping", "BloomAmount"), Some(1.0));
        assert_eq!(v.get("scene", "missing"), None);
    }
}
