//! Game sound effects (`.dba` DOMS banks), `.say` voice tables, and
//! `soundocc.txt` occlusion factors, played via `rodio`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use mtr_formats::dbl::Dbl;
use mtr_formats::hog::Hog;
use mtr_formats::sound::{parse_emitters_chunk, DbaBank, SoundEmitter};
use rodio::{buffer::SamplesBuffer, OutputStream, OutputStreamHandle, Sink, Source};

/// Sound occlusion factors from `data/soundocc.txt` (material -> volume multiplier in `0.0..=1.0`).
#[derive(Debug, Clone, Default)]
pub struct OcclusionTable {
    factors: HashMap<String, f32>,
}

impl OcclusionTable {
    pub fn parse(text: &str) -> Self {
        let mut factors = HashMap::new();
        for raw_line in text.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            let Some((mat, rest)) = line.split_once('=') else {
                continue;
            };
            let first_num = rest.split(';').next().unwrap_or("").trim();
            if let Ok(pct) = first_num.parse::<f32>() {
                factors.insert(
                    mat.trim().to_ascii_lowercase(),
                    (pct / 100.0).clamp(0.0, 1.0),
                );
            }
        }
        Self { factors }
    }

    pub fn factor(&self, material: &str) -> f32 {
        self.factors
            .get(&material.to_ascii_lowercase())
            .copied()
            .or_else(|| self.factors.get("default").copied())
            .unwrap_or(1.0)
    }
}

#[derive(Debug, Clone)]
pub struct SayPhrase {
    pub phrase: String,
    pub volume: f32,
}

/// Parsed `.SAY` category -> phrase mappings from `data/say.hog`.
#[derive(Debug, Clone, Default)]
pub struct SayTable {
    /// `(file_stem_lower, category_lower) -> SayPhrase`
    by_actor_cat: HashMap<(String, String), SayPhrase>,
    /// `category_lower -> SayPhrase` (first seen, fallback)
    by_cat: HashMap<String, SayPhrase>,
}

impl SayTable {
    pub fn parse_say_text(&mut self, stem: &str, text: &str) {
        let stem_low = stem.to_ascii_lowercase();
        let mut base_vol = 1.0f32;
        let mut cur_cat: Option<String> = None;
        let mut cur_vol: Option<f32> = None;

        for raw_line in text.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                cur_cat = Some(line[1..line.len() - 1].trim().to_ascii_lowercase());
                cur_vol = None;
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "volume" => {
                        if let Ok(vol) = val.parse::<f32>() {
                            if cur_cat.is_some() {
                                cur_vol = Some(vol);
                            } else {
                                base_vol = vol;
                            }
                        }
                    }
                    "phrase" => {
                        if let Some(cat) = &cur_cat {
                            if !val.is_empty() && !val.eq_ignore_ascii_case("sample") {
                                let entry = SayPhrase {
                                    phrase: val.to_string(),
                                    volume: cur_vol.unwrap_or(base_vol).clamp(0.0, 2.0),
                                };
                                self.by_actor_cat
                                    .entry((stem_low.clone(), cat.clone()))
                                    .or_insert_with(|| entry.clone());
                                self.by_cat.entry(cat.clone()).or_insert(entry);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn load_hog(path: &Path) -> Self {
        let mut table = Self::default();
        let Ok(file) = File::open(path) else {
            return table;
        };
        let Ok(mut hog) = Hog::open(BufReader::new(file)) else {
            return table;
        };
        let entries = hog.entries.clone();
        for entry in entries {
            if !entry.name.to_ascii_lowercase().ends_with(".say") {
                continue;
            }
            let Ok(bytes) = hog.read(&entry) else {
                continue;
            };
            let stem = Path::new(&entry.name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            table.parse_say_text(&stem, &text);
        }
        table
    }

    pub fn resolve(&self, actor: &str, category: &str) -> Option<&SayPhrase> {
        let cat = category.trim().to_ascii_lowercase();
        let act = actor.trim().to_ascii_lowercase();
        self.by_actor_cat
            .get(&(act, cat.clone()))
            .or_else(|| self.by_cat.get(&cat))
    }
}

#[derive(Clone)]
struct LoadedBank {
    bank: DbaBank,
    data: Arc<Vec<u8>>,
}

#[derive(Clone)]
pub struct DecodedSfx {
    pub samples: Arc<Vec<i16>>,
    pub sample_rate: u32,
    pub channels: u16,
    pub looping: bool,
}

struct ActiveSfx {
    sink: Sink,
    pos: Option<[f32; 3]>,
    base_volume: f32,
    looping: bool,
}

pub fn distance_attenuation(pos: [f32; 3], listener: [f32; 3]) -> f32 {
    let dx = pos[0] - listener[0];
    let dy = pos[1] - listener[1];
    let dz = pos[2] - listener[2];
    let d2 = dx * dx + dy * dy + dz * dz;
    // Smooth rolloff: 1.0 at 0m, 0.5 at 12m, silent beyond 60m.
    if d2 > 60.0 * 60.0 {
        0.0
    } else {
        (1.0 / (1.0 + d2 / (12.0 * 12.0))).clamp(0.0, 1.0)
    }
}

struct ActiveEmitter {
    emitter: SoundEmitter,
    sink: Option<Sink>,
}

pub struct SfxEngine {
    _stream: Option<OutputStream>,
    handle: Option<OutputStreamHandle>,
    banks: Vec<LoadedBank>,
    cache: HashMap<String, Option<DecodedSfx>>,
    active: HashMap<String, ActiveSfx>,
    emitters: Vec<ActiveEmitter>,
    pub say: SayTable,
    pub occlusion: OcclusionTable,
    stream_dir: Option<std::path::PathBuf>,
    pub muted: bool,
    pub resolved_calls: usize,
    pub unresolved_calls: usize,
    pub empty_calls: usize,
}

impl SfxEngine {
    pub fn load(root: Option<&Path>, level: Option<&str>, headless: bool) -> Self {
        let mut banks = Vec::new();
        let mut say = SayTable::default();
        let mut occlusion = OcclusionTable::default();

        if let Some(root) = root {
            let sound_dir = root.join("data_dx").join("sound");
            let mut want = Vec::new();
            if let Some(lvl) = level {
                want.push(format!("{lvl}.dba"));
            }
            want.push("Characters.dba".to_string());
            want.push("menu.dba".to_string());

            if let Ok(entries) = fs::read_dir(&sound_dir) {
                let files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
                for target in want {
                    if let Some(path) = files.iter().find(|p| {
                        p.file_name()
                            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&target))
                    }) {
                        if let Ok(bytes) = fs::read(path) {
                            if let Ok(bank) = DbaBank::parse(&bytes) {
                                banks.push(LoadedBank {
                                    bank,
                                    data: Arc::new(bytes),
                                });
                            }
                        }
                    }
                }
            }

            say = SayTable::load_hog(&root.join("data").join("say.hog"));
            if let Ok(occ_text) = fs::read_to_string(root.join("data").join("soundocc.txt")) {
                occlusion = OcclusionTable::parse(&occ_text);
            }
        }

        let (stream, handle) = if headless {
            (None, None)
        } else {
            match OutputStream::try_default() {
                Ok((s, h)) => (Some(s), Some(h)),
                Err(_) => (None, None),
            }
        };

        Self {
            _stream: stream,
            handle,
            banks,
            cache: HashMap::new(),
            active: HashMap::new(),
            emitters: Vec::new(),
            say,
            occlusion,
            stream_dir: root.map(|r| r.join("data_dx").join("stream")),
            muted: false,
            resolved_calls: 0,
            unresolved_calls: 0,
            empty_calls: 0,
        }
    }

    pub fn loaded_sound_count(&self) -> usize {
        self.banks
            .iter()
            .map(|b| b.bank.sounds.len() + b.bank.cues.len())
            .sum()
    }

    pub fn resolve(&mut self, name: &str) -> Option<DecodedSfx> {
        let key = name.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        let mut found = None;
        for lb in &self.banks {
            if let Ok((wave, samples)) = lb.bank.decode_sound_pcm(&lb.data, &key) {
                found = Some(DecodedSfx {
                    samples: Arc::new(samples),
                    sample_rate: wave.sample_rate,
                    channels: wave.channels,
                    looping: wave.looping || key.ends_with("_loop"),
                });
                break;
            }
        }
        self.cache.insert(key, found.clone());
        found
    }

    pub fn play(
        &mut self,
        name: &str,
        pos: Option<[f32; 3]>,
        listener_pos: [f32; 3],
        volume: f32,
    ) -> bool {
        let key = name.trim().to_ascii_lowercase();
        if key.is_empty() {
            self.empty_calls += 1;
            return false;
        }
        let Some(sfx) = self.resolve(&key) else {
            self.unresolved_calls += 1;
            return false;
        };
        self.resolved_calls += 1;

        let occ_mul = if pos.is_some_and(|p| (p[1] - listener_pos[1]).abs() > 4.0) {
            self.occlusion.factor("default")
        } else {
            1.0
        };
        let atten = pos.map_or(1.0, |p| distance_attenuation(p, listener_pos));
        let eff_vol = if self.muted {
            0.0
        } else {
            (volume * atten * occ_mul).clamp(0.0, 1.5)
        };

        // Prune finished one-shot sinks.
        self.active.retain(|_, a| !a.sink.empty());

        if let Some(existing) = self.active.get_mut(&key) {
            if existing.looping {
                existing.pos = pos;
                existing.base_volume = volume;
                existing.sink.set_volume(eff_vol);
                return true;
            }
        }

        let Some(handle) = &self.handle else {
            return true;
        };
        let Ok(sink) = Sink::try_new(handle) else {
            return true;
        };
        let buf = SamplesBuffer::new(sfx.channels, sfx.sample_rate, (*sfx.samples).clone());
        if sfx.looping {
            sink.append(buf.repeat_infinite());
        } else {
            sink.append(buf);
        }
        sink.set_volume(eff_vol);
        self.active.insert(
            key,
            ActiveSfx {
                sink,
                pos,
                base_volume: volume,
                looping: sfx.looping,
            },
        );
        true
    }

    pub fn play_speak(
        &mut self,
        actor_name: &str,
        line: &str,
        pos: Option<[f32; 3]>,
        listener_pos: [f32; 3],
    ) -> bool {
        if let Some(phrase) = self.say.resolve(actor_name, line).cloned() {
            return self.play(&phrase.phrase, pos, listener_pos, phrase.volume);
        }
        self.play(line, pos, listener_pos, 1.0)
    }

    /// Plays a `.cut` sound event (`0x1C`, e.g. `lzfly.wav` -> `LZFLY.OGG` in `common.hog`,
    /// or `.dba` fallback).
    pub fn play_cutscene_sound(&mut self, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            self.empty_calls += 1;
            return false;
        }
        let stem = trimmed
            .strip_suffix(".wav")
            .or_else(|| trimmed.strip_suffix(".WAV"))
            .or_else(|| trimmed.strip_suffix(".ogg"))
            .or_else(|| trimmed.strip_suffix(".OGG"))
            .unwrap_or(trimmed);
        if self.play(stem, None, [0.0; 3], 1.0) {
            return true;
        }
        self.unresolved_calls = self.unresolved_calls.saturating_sub(1);
        let ogg_name = format!("{stem}.ogg");
        if let Some(dir) = &self.stream_dir {
            for hog_name in ["common.hog", "english.hog"] {
                let hog_path = dir.join(hog_name);
                let Ok(file) = File::open(&hog_path) else {
                    continue;
                };
                let Ok(mut hog) = Hog::open(BufReader::new(file)) else {
                    continue;
                };
                let entry = hog
                    .entries
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case(&ogg_name))
                    .cloned();
                let Some(entry) = entry else {
                    continue;
                };
                let Ok(bytes) = hog.read(&entry) else {
                    continue;
                };
                self.resolved_calls += 1;
                if let Some(handle) = &self.handle {
                    if !self.muted {
                        if let (Ok(sink), Ok(dec)) = (
                            Sink::try_new(handle),
                            rodio::Decoder::new(std::io::Cursor::new(bytes)),
                        ) {
                            sink.append(dec);
                            sink.detach();
                        }
                    }
                }
                return true;
            }
        }
        self.unresolved_calls += 1;
        false
    }

    pub fn stop(&mut self, name: &str) {
        let key = name.trim().to_ascii_lowercase();
        if key.is_empty() {
            self.empty_calls += 1;
            return;
        }
        if let Some(active) = self.active.remove(&key) {
            active.sink.stop();
        }
    }

    pub fn stop_all(&mut self) {
        for (_, active) in self.active.drain() {
            active.sink.stop();
        }
    }

    pub fn set_volume(&mut self, name: &str, volume: f32) {
        let key = name.trim().to_ascii_lowercase();
        if let Some(active) = self.active.get_mut(&key) {
            active.base_volume = volume.clamp(0.0, 2.0);
            if !self.muted {
                active.sink.set_volume(active.base_volume);
            }
        }
    }

    pub fn set_muted(&mut self, muted: bool, listener_pos: [f32; 3]) {
        self.muted = muted;
        self.update_listener(listener_pos);
    }

    pub fn update_listener(&mut self, listener_pos: [f32; 3]) {
        self.active.retain(|_, a| !a.sink.empty());
        for active in self.active.values_mut() {
            if self.muted {
                active.sink.set_volume(0.0);
            } else {
                let atten = active
                    .pos
                    .map_or(1.0, |p| distance_attenuation(p, listener_pos));
                active
                    .sink
                    .set_volume((active.base_volume * atten).clamp(0.0, 1.5));
            }
        }
        for em in &mut self.emitters {
            if let Some(sink) = &em.sink {
                if self.muted {
                    sink.set_volume(0.0);
                } else {
                    sink.set_volume(emitter_volume(&em.emitter, listener_pos));
                }
            }
        }
    }

    pub fn load_emitters_from_dbl(&mut self, dbl_path: &Path, listener_pos: [f32; 3]) -> usize {
        self.emitters.clear();
        let Ok(bytes) = fs::read(dbl_path) else {
            return 0;
        };
        let Ok(dbl) = Dbl::parse(&bytes) else {
            return 0;
        };
        let mut parsed = Vec::new();
        for ch in &dbl.chunks {
            if ch.kind == 0x0600 {
                if let Ok(mut list) = parse_emitters_chunk(ch.trimmed()) {
                    parsed.append(&mut list);
                }
            }
        }
        for em in parsed {
            let mut sink_opt = None;
            if let Some(sfx) = self.resolve(&em.sound_name) {
                if let Some(handle) = &self.handle {
                    if let Ok(sink) = Sink::try_new(handle) {
                        let buf = SamplesBuffer::new(
                            sfx.channels,
                            sfx.sample_rate,
                            (*sfx.samples).clone(),
                        );
                        sink.append(buf.repeat_infinite());
                        let vol = if self.muted {
                            0.0
                        } else {
                            emitter_volume(&em, listener_pos)
                        };
                        sink.set_volume(vol);
                        sink_opt = Some(sink);
                    }
                }
            }
            self.emitters.push(ActiveEmitter {
                emitter: em,
                sink: sink_opt,
            });
        }
        self.emitters.len()
    }

    pub fn emitter_debug_boxes(&self) -> Vec<([f32; 3], [f32; 3], [f32; 4])> {
        self.emitters
            .iter()
            .map(|e| {
                let p = e.emitter.position;
                let r = 0.35f32;
                (
                    [p[0] - r, p[1] - r, p[2] - r],
                    [p[0] + r, p[1] + r, p[2] + r],
                    [0.1, 0.9, 0.4, 0.65],
                )
            })
            .collect()
    }
}

fn emitter_volume(em: &SoundEmitter, listener: [f32; 3]) -> f32 {
    let dx = em.position[0] - listener[0];
    let dy = em.position[1] - listener[1];
    let dz = em.position[2] - listener[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let max_r = em.radius.max(1.0);
    if dist >= max_r {
        0.0
    } else {
        let t = 1.0 - (dist / max_r);
        (em.volume.clamp(0.0, 1.5) * t * t).clamp(0.0, 1.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_soundocc_and_say_text() {
        let occ = OcclusionTable::parse("# comment\ndefault= 60;\nglass= 75;\n");
        assert!((occ.factor("glass") - 0.75).abs() < 1e-6);
        assert!((occ.factor("unknown") - 0.60).abs() < 1e-6);

        let mut say = SayTable::default();
        say.parse_say_text(
            "AA",
            "volume=0.8\n[fsp]\nsfx\nphrase=ant_alert\n[cl]\nphrase=sample\n",
        );
        let p = say.resolve("aa", "fsp").expect("ant_alert");
        assert_eq!(p.phrase, "ant_alert");
        assert!((p.volume - 0.8).abs() < 1e-6);
        assert!(say.resolve("aa", "cl").is_none());
    }

    #[test]
    fn distance_attenuation_rolls_off_cleanly() {
        assert!((distance_attenuation([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!((distance_attenuation([12.0, 0.0, 0.0], [0.0, 0.0, 0.0]) - 0.5).abs() < 1e-6);
        assert_eq!(distance_attenuation([70.0, 0.0, 0.0], [0.0, 0.0, 0.0]), 0.0);
    }

    #[test]
    fn resolves_cutscene_sounds_from_stream_hogs() {
        let base = std::env::var_os("MTR_GAME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var_os("HOME").unwrap_or_default();
                std::path::PathBuf::from(home).join("Downloads/Meet the Robinson")
            });
        if !base.join("data_dx/stream/common.hog").is_file() {
            return;
        }
        let mut sfx = SfxEngine::load(Some(&base), None, true);
        let names = [
            "AR_sphere.wav",
            "BHG_001.wav",
            "BHG_002.wav",
            "BHG_003.wav",
            "BHG_004.wav",
            "GS_can.wav",
            "OLD_01.wav",
            "OLD_02.wav",
            "OLD_03.wav",
            "Sub_boss.wav",
            "Sub_boss2.wav",
            "convTest.wav",
            "lab_explode",
            "lzfly.wav",
        ];
        let hits = names.iter().filter(|n| sfx.play_cutscene_sound(n)).count();
        assert_eq!(hits, 12);
    }
}
