//! `data/WorldDatabase.txt`: per-level settings in INI style.
//!
//! ```text
//! [defaultsection]
//! musiclist = *wilbur_01
//! ...
//! [a1_robinson]
//! musiclist = *a1_robinson
//! intromovie = hfe
//! ```
//!
//! Section names are matched case-insensitively (the file mixes `a1_robinsonHouse_ext`
//! and `a1_SubBasement3`). A key a level leaves out comes from `[defaultsection]`.
//!
//! `musiclist = *name` names a track in `data_dx/stream/music.hog`: `NAME.OGG`. Every
//! `musiclist` in the shipped file matches a track there.

use std::collections::HashMap;

const DEFAULT_SECTION: &str = "defaultsection";

#[derive(Debug, Clone, Default)]
pub struct WorldDatabase {
    /// Lower-cased section name -> (lower-cased key -> value).
    sections: HashMap<String, HashMap<String, String>>,
}

impl WorldDatabase {
    pub fn parse(text: &str) -> Self {
        let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut current: Option<String> = None;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty()
                || line.starts_with("//")
                || line.starts_with(';')
                || line.starts_with('#')
            {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let name = name.trim().to_ascii_lowercase();
                sections.entry(name.clone()).or_default();
                current = Some(name);
                continue;
            }
            if let (Some(section), Some((k, v))) = (&current, line.split_once('=')) {
                sections
                    .entry(section.clone())
                    .or_default()
                    .insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        WorldDatabase { sections }
    }

    pub fn has_level(&self, level: &str) -> bool {
        self.sections.contains_key(&level.to_ascii_lowercase())
    }

    /// A level's value for `key`, falling back to `[defaultsection]`.
    pub fn get(&self, level: &str, key: &str) -> Option<&str> {
        let key = key.to_ascii_lowercase();
        [level.to_ascii_lowercase(), DEFAULT_SECTION.to_string()]
            .iter()
            .find_map(|s| self.sections.get(s)?.get(&key))
            .map(String::as_str)
    }

    /// The file name inside `music.hog` of a level's music (`*a1_robinson` -> `A1_ROBINSON.OGG`).
    pub fn music_track(&self, level: &str) -> Option<String> {
        let list = self.get(level, "musiclist")?;
        let name = list.trim().strip_prefix('*').unwrap_or(list).trim();
        (!name.is_empty()).then(|| format!("{}.OGG", name.to_ascii_uppercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[defaultsection]\r\nmusiclist = *wilbur_01\r\nflags = single\r\n\r\n\
        [a1_robinson]\r\nmusiclist = *a1_robinson\r\nintromovie = hfe\r\n\r\n\
        [a1_SubBasement3]\r\ndisplayname = LevelName_sb3\r\n";

    #[test]
    fn level_values_with_default_fallback() {
        let db = WorldDatabase::parse(SAMPLE);
        assert_eq!(db.get("a1_robinson", "intromovie"), Some("hfe"));
        assert_eq!(db.get("a1_robinson", "flags"), Some("single"));
        assert_eq!(db.get("a1_robinson", "missing"), None);
    }

    #[test]
    fn music_track_names_match_music_hog() {
        let db = WorldDatabase::parse(SAMPLE);
        assert_eq!(
            db.music_track("a1_robinson").as_deref(),
            Some("A1_ROBINSON.OGG")
        );
        // Case-insensitive section, and a level without its own list uses the default.
        assert!(db.has_level("A1_SUBBASEMENT3"));
        assert_eq!(
            db.music_track("a1_subbasement3").as_deref(),
            Some("WILBUR_01.OGG")
        );
    }
}
