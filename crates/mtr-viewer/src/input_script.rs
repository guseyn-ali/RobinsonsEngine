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
        "enter" => Ok(KeyCode::Enter),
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

/// Headless autopilot (`--goto "x,z;x,z"`): steers Wilbur through level-space waypoints in
/// order, so a route can be replayed without working out camera-relative keys.
/// `@node` finds its own way to a scene node (`route.rs`), and `!K` taps key K, then waits 0.5 s.
#[derive(Debug, Clone, Default)]
pub struct Waypoints {
    /// `@node` / `!K` steps still to run, keyed by the point they come before.
    actions: Vec<(usize, RouteAction)>,
    /// x, z and seconds to wait there once reached.
    points: Vec<[f32; 3]>,
    next: usize,
    /// When the current wait ends (script time).
    wait_until: Option<f32>,
    /// Position and time of the last progress check, for [`Waypoints::stuck`].
    check: Option<([f32; 3], f32)>,
}

impl Waypoints {
    /// Within this many metres (horizontally) a waypoint counts as reached.
    const REACHED: f32 = 0.6;

    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut points = Vec::new();
        let mut actions = Vec::new();
        for raw in spec.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(node) = raw.strip_prefix('@') {
                actions.push((points.len(), RouteAction::GoTo(node.to_owned())));
                continue;
            }
            if let Some(node) = raw.strip_prefix('=') {
                actions.push((points.len(), RouteAction::Face(node.to_owned())));
                continue;
            }
            if let Some(k) = raw.strip_prefix('!') {
                actions.push((points.len(), RouteAction::Tap(parse_key(k)?)));
                continue;
            }
            let v: Vec<f32> = raw
                .split(',')
                .map(|n| n.trim().parse::<f32>())
                .collect::<Result<_, _>>()
                .map_err(|e| format!("waypoint {raw:?}: {e}"))?;
            match v.as_slice() {
                [x, z] => points.push([*x, *z, 0.0]),
                [x, z, w] => points.push([*x, *z, *w]),
                _ => return Err(format!("waypoint {raw:?}: want x,z or x,z,wait")),
            }
        }
        Ok(Waypoints {
            actions,
            points,
            next: 0,
            wait_until: None,
            check: None,
        })
    }

    /// Unit direction (y = 0) towards the next waypoint from `pos` at script time `t`, moving
    /// on past any that are reached (returned so the caller can log them) once their wait is
    /// over; `None` while waiting and once all are reached.
    pub fn steer(&mut self, pos: [f32; 3], t: f32) -> (Option<[f32; 3]>, Vec<usize>) {
        let mut reached = Vec::new();
        while let Some(p) = self.points.get(self.next) {
            // An action comes first: wait for the caller to take it.
            if self.actions.first().is_some_and(|(i, _)| *i <= self.next) {
                break;
            }
            if let Some(until) = self.wait_until {
                if t < until {
                    return (None, reached);
                }
                self.wait_until = None;
                self.next += 1;
                continue;
            }
            let (dx, dz) = (p[0] - pos[0], p[1] - pos[2]);
            let d = (dx * dx + dz * dz).sqrt();
            if d > Self::REACHED {
                return (Some([dx / d, 0.0, dz / d]), reached);
            }
            reached.push(self.next);
            self.wait_until = Some(t + p[2]);
        }
        (None, reached)
    }

    /// True (at most every half second) when Wilbur has moved under 0.4 m since the last
    /// check while steering: the autopilot then jumps, to get up ledges.
    pub fn stuck(&mut self, pos: [f32; 3], t: f32) -> bool {
        let Some((p, t0)) = self.check else {
            self.check = Some((pos, t));
            return false;
        };
        if t - t0 < 0.5 {
            return false;
        }
        self.check = Some((pos, t));
        // Height counts too: climbing a ladder is progress, not being stuck.
        let moved = (0..3).map(|i| (pos[i] - p[i]).powi(2)).sum::<f32>().sqrt();
        moved < 0.4 && self.next < self.points.len() && self.wait_until.is_none()
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// True once every waypoint and action is done.
    pub fn finished(&self) -> bool {
        self.actions.is_empty() && self.next >= self.points.len()
    }

    /// The `@node` or `!K` step that is due now, if any. Follow it with [`Self::insert`].
    pub fn take_action(&mut self) -> Option<RouteAction> {
        let due = self.wait_until.is_none() && self.actions.first()?.0 <= self.next;
        due.then(|| self.actions.remove(0).1)
    }

    /// Puts `points` (x, z, wait) before the next waypoint.
    pub fn insert(&mut self, points: &[[f32; 3]]) {
        for (i, _) in &mut self.actions {
            *i += points.len();
        }
        self.points
            .splice(self.next..self.next, points.iter().copied());
    }
}

/// A `--goto` step that isn't a fixed point.
#[derive(Debug, Clone, PartialEq)]
pub enum RouteAction {
    /// Walk to a scene node or actor.
    GoTo(String),
    /// Look at one without walking there.
    Face(String),
    Tap(KeyCode),
}

#[cfg(test)]
mod waypoint_tests {
    use super::{RouteAction, Waypoints};
    use winit::keyboard::KeyCode;

    #[test]
    fn actions_run_between_waypoints() {
        let mut w = Waypoints::parse("0,0; !E; @door; 9,0").unwrap();
        assert_eq!(w.take_action(), None);
        // Reaching the first point ends its (zero) wait, then stops for the action.
        assert_eq!(w.steer([0.0; 3], 0.0).0, None);
        assert_eq!(w.take_action(), Some(RouteAction::Tap(KeyCode::KeyE)));
        w.insert(&[[0.0, 0.0, 0.5]]);
        assert_eq!(w.steer([0.0; 3], 1.0).0, None);
        assert_eq!(w.take_action(), None);
        assert_eq!(w.steer([0.0; 3], 1.6).0, None);
        assert_eq!(w.take_action(), Some(RouteAction::GoTo("door".into())));
        w.insert(&[[0.0, 5.0, 0.0]]);
        assert_eq!(w.steer([0.0; 3], 1.7).0, Some([0.0, 0.0, 1.0]));
        assert_eq!(w.steer([0.0, 0.0, 5.0], 2.0).1, vec![2]);
    }

    #[test]
    fn steers_to_each_waypoint_in_turn() {
        let mut w = Waypoints::parse("3,0; 3,4,1").unwrap();
        let (d, r) = w.steer([0.0, 0.0, 0.0], 0.0);
        assert_eq!(d, Some([1.0, 0.0, 0.0]));
        assert!(r.is_empty());
        let (d, r) = w.steer([3.0, 5.0, 0.2], 1.0);
        assert_eq!(r, vec![0]);
        let d = d.unwrap();
        assert!(d[0].abs() < 1e-6 && (d[2] - 1.0).abs() < 1e-6);
        // The last waypoint waits a second, then the route is done.
        assert_eq!(w.steer([3.0, 0.0, 4.0], 2.0), (None, vec![1]));
        assert_eq!(w.steer([3.0, 0.0, 4.0], 2.5), (None, vec![]));
        assert_eq!(w.steer([3.0, 0.0, 4.0], 3.5), (None, vec![]));
        assert!(Waypoints::parse("1,2,3,4").is_err());
    }
}
