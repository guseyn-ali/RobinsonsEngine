//! Headless input script (`--input`) and per-frame player trace (`--trace-player`)
//! for reproducible traversal testing without opening a window.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use winit::keyboard::KeyCode;

#[derive(Debug, Clone)]
enum InputEvent {
    Hold { key: KeyCode, start: f32, end: f32 },
    Tap { key: KeyCode, at: f32 },
}

/// Parsed sequence of timed key holds (`W:0-1.5`) and taps (`Space@0.6`).
#[derive(Debug, Clone, Default)]
pub struct InputScript {
    events: Vec<InputEvent>,
}

impl InputScript {
    /// Parses a comma-separated list of `KEY:start-end` and `KEY@time` tokens.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut events = Vec::new();
        for raw in spec.split(',') {
            let tok = raw.trim();
            if tok.is_empty() {
                continue;
            }
            if let Some((k, span)) = tok.split_once(':') {
                let key = parse_key(k.trim())?;
                let (a, b) = span
                    .split_once('-')
                    .ok_or_else(|| format!("expected start-end in {tok:?}"))?;
                let start: f32 = a
                    .trim()
                    .parse()
                    .map_err(|_| format!("bad start time in {tok:?}"))?;
                let end: f32 = b
                    .trim()
                    .parse()
                    .map_err(|_| format!("bad end time in {tok:?}"))?;
                events.push(InputEvent::Hold { key, start, end });
            } else if let Some((k, t)) = tok.split_once('@') {
                let key = parse_key(k.trim())?;
                let at: f32 = t
                    .trim()
                    .parse()
                    .map_err(|_| format!("bad time in {tok:?}"))?;
                events.push(InputEvent::Tap { key, at });
            } else {
                return Err(format!("expected KEY:start-end or KEY@time, got {tok:?}"));
            }
        }
        Ok(Self { events })
    }

    /// Total duration covered by the script (in seconds).
    pub fn duration(&self) -> f32 {
        self.events
            .iter()
            .map(|e| match *e {
                InputEvent::Hold { end, .. } => end,
                InputEvent::Tap { at, .. } => at + 0.05,
            })
            .fold(0.0_f32, f32::max)
    }

    /// Keys active during the step `[t, t + dt)`.
    pub fn keys_at(&self, t: f32, dt: f32) -> HashSet<KeyCode> {
        let mut out = HashSet::new();
        for e in &self.events {
            match *e {
                InputEvent::Hold { key, start, end } => {
                    if t + 1e-4 >= start && t <= end + 1e-4 {
                        out.insert(key);
                    }
                }
                InputEvent::Tap { key, at } => {
                    if at >= t - 1e-4 && at < t + dt - 1e-4 {
                        out.insert(key);
                    }
                }
            }
        }
        out
    }
}

fn parse_key(name: &str) -> Result<KeyCode, String> {
    match name.to_ascii_lowercase().as_str() {
        "w" | "up" => Ok(KeyCode::KeyW),
        "s" | "down" => Ok(KeyCode::KeyS),
        "a" | "left" => Ok(KeyCode::KeyA),
        "d" | "right" => Ok(KeyCode::KeyD),
        "space" => Ok(KeyCode::Space),
        "shift" | "lshift" => Ok(KeyCode::ShiftLeft),
        "ctrl" | "lctrl" => Ok(KeyCode::ControlLeft),
        "e" => Ok(KeyCode::KeyE),
        "j" => Ok(KeyCode::KeyJ),
        "k" => Ok(KeyCode::KeyK),
        "tab" => Ok(KeyCode::Tab),
        "q" => Ok(KeyCode::KeyQ),
        "f" => Ok(KeyCode::KeyF),
        _ => Err(format!("unknown key {name:?}")),
    }
}

/// Plain-text per-frame player state recorder (`--trace-player`).
pub struct PlayerTrace {
    lines: Vec<String>,
}

impl PlayerTrace {
    pub fn new() -> Self {
        Self {
            lines: vec![
                "# t state motion pos_x pos_y pos_z vel_y speed on_ground".to_owned(),
            ],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        t: f32,
        state: &str,
        motion: &str,
        pos: [f32; 3],
        vel_y: f32,
        speed: f32,
        on_ground: bool,
    ) {
        self.lines.push(format!(
            "{t:.3} {state} {motion} {:.3} {:.3} {:.3} {vel_y:.3} {speed:.3} {on_ground}",
            pos[0], pos[1], pos[2]
        ));
    }

    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut f = std::fs::File::create(path)?;
        for line in &self.lines {
            writeln!(f, "{line}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_holds_and_taps() {
        let s = InputScript::parse("W:0-1.5,Shift:0-1.5,Space@0.6,E@2.0").unwrap();
        assert!((s.duration() - 2.05).abs() < 1e-4);
        let k0 = s.keys_at(0.0, 1.0 / 60.0);
        assert!(k0.contains(&KeyCode::KeyW));
        assert!(k0.contains(&KeyCode::ShiftLeft));
        assert!(!k0.contains(&KeyCode::Space));

        let k_jump = s.keys_at(0.6, 1.0 / 60.0);
        assert!(k_jump.contains(&KeyCode::Space));

        let k_e = s.keys_at(2.0, 1.0 / 60.0);
        assert!(k_e.contains(&KeyCode::KeyE));
        assert!(!k_e.contains(&KeyCode::KeyW));
    }

    #[test]
    fn rejects_bad_syntax() {
        assert!(InputScript::parse("W:1.0").is_err());
        assert!(InputScript::parse("BogusKey@0.5").is_err());
    }
}
