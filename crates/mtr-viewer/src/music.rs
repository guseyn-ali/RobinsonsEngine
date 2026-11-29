//! Level music: the track the game plays for a level, looked up the way the game does
//! (`data/WorldDatabase.txt` `musiclist` -> `NAME.OGG` in `data_dx/stream/music.hog`),
//! decoded and looped with rodio.

use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use mtr_formats::{hog::Hog, worlddb::WorldDatabase};
use rodio::{Decoder, OutputStream, Sink, Source};

/// The game install folder (the one holding `data/` and `data_dx/`) above `file`.
pub fn game_root(file: &Path) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .find(|dir| dir.join("data_dx").is_dir() && dir.join("data").is_dir())
        .map(Path::to_path_buf)
}

/// The level name for a level file: `…/Worlds/a1_robinson/a1_robinson.DBL` -> `a1_robinson`.
pub fn level_name(file: &Path) -> Option<String> {
    let parent = file.parent()?;
    let grand = parent.parent()?;
    let in_worlds = grand
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("worlds"));
    in_worlds.then(|| file.file_stem().map(|s| s.to_string_lossy().into_owned()))?
}

/// Which track to play for `file`. `requested` is the user's `--music` value: `None`
/// means "the level's own track", `Some("none")` means silence.
pub fn choose_track(root: &Path, file: &Path, requested: Option<&str>) -> Result<Option<String>> {
    match requested {
        Some(r) if r.eq_ignore_ascii_case("none") => Ok(None),
        Some(r) => {
            let name = r.to_ascii_uppercase();
            Ok(Some(if name.ends_with(".OGG") {
                name
            } else {
                format!("{name}.OGG")
            }))
        }
        None => {
            let Some(level) = level_name(file) else {
                return Ok(None);
            };
            let db_path = root.join("data").join("WorldDatabase.txt");
            let text = std::fs::read_to_string(&db_path)
                .with_context(|| format!("reading {}", db_path.display()))?;
            let db = WorldDatabase::parse(&text);
            Ok(db
                .has_level(&level)
                .then(|| db.music_track(&level))
                .flatten())
        }
    }
}

/// Reads one track's Ogg Vorbis bytes from `music.hog`.
pub fn read_track(root: &Path, track: &str) -> Result<Vec<u8>> {
    let hog_path = root.join("data_dx").join("stream").join("music.hog");
    let file = File::open(&hog_path).with_context(|| format!("opening {}", hog_path.display()))?;
    let mut hog = Hog::open(BufReader::new(file))?;
    let Some(entry) = hog.find(track).cloned() else {
        bail!("{track} is not in {}", hog_path.display());
    };
    Ok(hog.read(&entry)?)
}

/// Looping music output. Keep it alive for as long as the music should play.
pub struct Music {
    // The stream must outlive the sink, or playback stops.
    _stream: OutputStream,
    sink: Sink,
    pub track: String,
    pub sample_rate: u32,
    pub channels: u16,
}

impl Music {
    pub fn play(track: String, ogg: Vec<u8>) -> Result<Self> {
        let source = Decoder::new(Cursor::new(ogg)).context("decoding Ogg Vorbis")?;
        let (sample_rate, channels) = (source.sample_rate(), source.channels());
        let (stream, handle) = OutputStream::try_default().context("opening the audio output")?;
        let sink = Sink::try_new(&handle).context("creating the audio sink")?;
        sink.append(source.repeat_infinite());
        Ok(Music {
            _stream: stream,
            sink,
            track,
            sample_rate,
            channels,
        })
    }

    /// Toggles mute and returns whether it is now muted.
    pub fn toggle_mute(&self) -> bool {
        let muted = self.sink.volume() > 0.0;
        self.sink.set_volume(if muted { 0.0 } else { 1.0 });
        muted
    }

    pub fn is_muted(&self) -> bool {
        self.sink.volume() == 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_name_only_for_files_under_worlds() {
        let p = Path::new("/g/data_dx/Worlds/a1_robinson/a1_robinson.DBL");
        assert_eq!(level_name(p).as_deref(), Some("a1_robinson"));
        let p = Path::new("/g/data_dx/worlds/a1_SubBasement3/a1_SubBasement3.dbl");
        assert_eq!(level_name(p).as_deref(), Some("a1_SubBasement3"));
        assert_eq!(
            level_name(Path::new("/g/data_dx/avatars/wilbur_low.DBL")),
            None
        );
    }

    #[test]
    fn requested_track_names_are_normalised() {
        let root = Path::new("/nonexistent");
        let f = Path::new("/nonexistent/data_dx/avatars/x.DBL");
        assert_eq!(
            choose_track(root, f, Some("frankie")).unwrap().as_deref(),
            Some("FRANKIE.OGG")
        );
        assert_eq!(
            choose_track(root, f, Some("Frankie.ogg"))
                .unwrap()
                .as_deref(),
            Some("FRANKIE.OGG")
        );
        assert_eq!(choose_track(root, f, Some("none")).unwrap(), None);
        // Not a level and nothing requested: no music, and the database is never read.
        assert_eq!(choose_track(root, f, None).unwrap(), None);
    }
}
