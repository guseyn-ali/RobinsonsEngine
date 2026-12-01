//! Optional `.sx` script runtime for levels (`--scripts`), driven by `<level>.AP`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use mtr_formats::ap::ApFile;
use mtr_formats::sx::SxScript;
use mtr_vm::{HostAction, ScriptWorld, WorldHost};

use crate::{cast, music, scene};

pub struct ScriptRuntime {
    pub world: ScriptWorld,
    pub host: WorldHost,
    pub hidden_actors: HashSet<String>,
    pub actions_logged: usize,
    pub on_screen_events: Vec<String>,
    logged_once: HashSet<String>,
}

fn find_script_case_insensitive(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let lower = name.to_ascii_lowercase();
    let entries = std::fs::read_dir(dir).ok()?;
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().to_ascii_lowercase() == lower {
            return Some(e.path());
        }
    }
    None
}

impl ScriptRuntime {
    /// Loads `<level>.sx`, `avatars/wilbur.sx`, and every `<level>.AP` `ai=` script + parameters.
    pub fn load_level(
        file: &Path,
        scene: &scene::Scene,
        cast: &[cast::CastMember],
    ) -> Option<Self> {
        let root = music::game_root(file)?;
        let stem = file.file_stem()?.to_string_lossy().into_owned();
        let scripts_dir = root.join("data/scripts");
        let mut world = ScriptWorld::default();
        let mut host = WorldHost::new(&stem);
        let mut sx_cache: HashMap<PathBuf, SxScript> = HashMap::new();

        let mut node_pos: HashMap<String, [f32; 3]> = HashMap::new();
        for (name, pos, _) in &scene.node_positions {
            node_pos.insert(name.to_ascii_lowercase(), *pos);
        }
        for c in cast {
            node_pos.entry(c.node.to_ascii_lowercase()).or_insert(c.pos);
        }

        // 1. Level script (<stem>.sx)
        if let Some(p) = find_script_case_insensitive(&scripts_dir, &format!("{stem}.sx")) {
            if let Ok(bytes) = std::fs::read(&p) {
                if let Ok(sx) = SxScript::parse(&bytes) {
                    let h = world.spawn(&stem, &sx);
                    host.register_actor(h, &stem, [0.0, 0.0, 0.0]);
                    sx_cache.insert(p, sx);
                }
            }
        }

        // 2. Player avatar script (data/avatars/wilbur.sx)
        let avatar_sx = root.join("data/avatars/wilbur.sx");
        if let Ok(bytes) = std::fs::read(&avatar_sx) {
            if let Ok(sx) = SxScript::parse(&bytes) {
                let pos = node_pos.get("start_position").copied().unwrap_or([0.0; 3]);
                let h = world.spawn("player", &sx);
                host.register_actor(h, "player", pos);
                host.set_avatar(h);
            }
        }

        // 3. All placed objects from <level>.AP
        let ap_path = file.with_extension("AP");
        let mut ap_count = 0usize;
        if let Ok(ap_text) = std::fs::read_to_string(&ap_path) {
            if let Ok(ap) = ApFile::parse(&ap_text) {
                for sec in &ap.sections {
                    let Some(script_name) = sec.script() else {
                        continue;
                    };
                    let Some(p) = find_script_case_insensitive(&scripts_dir, script_name) else {
                        continue;
                    };
                    if !sx_cache.contains_key(&p) {
                        if let Ok(bytes) = std::fs::read(&p) {
                            if let Ok(sx) = SxScript::parse(&bytes) {
                                sx_cache.insert(p.clone(), sx);
                            }
                        }
                    }
                    let Some(sx) = sx_cache.get(&p) else {
                        continue;
                    };
                    let pos = node_pos
                        .get(&sec.name.to_ascii_lowercase())
                        .copied()
                        .unwrap_or([0.0; 3]);
                    let h = world.spawn(&sec.name, sx);
                    host.register_actor(h, &sec.name, pos);
                    host.load_ap_section(h, &sec.entries);
                    ap_count += 1;
                }
            }
        }

        // 4. Register remaining scene nodes & cast as non-scripted actors.
        let mut next_static = 100_000u32;
        for (name, pos, _) in &scene.node_positions {
            if !host.name_to_handle.contains_key(&name.to_ascii_lowercase()) {
                host.register_actor(next_static, name, *pos);
                next_static += 1;
            }
        }
        for c in cast {
            if !host
                .name_to_handle
                .contains_key(&c.node.to_ascii_lowercase())
            {
                host.register_actor(next_static, &c.node, c.pos);
                next_static += 1;
            }
        }

        if world.instances.is_empty() {
            println!("scripts: none found for {stem}");
            return None;
        }

        println!(
            "scripts: {} instances ({ap_count} from .AP, {} distinct .sx), {} actors registered",
            world.instances.len(),
            sx_cache.len(),
            host.actors.len()
        );

        Some(Self {
            world,
            host,
            hidden_actors: HashSet::new(),
            actions_logged: 0,
            on_screen_events: Vec::new(),
            logged_once: HashSet::new(),
        })
    }

    pub fn step(&mut self, dt: f32, cast: &mut [cast::CastMember]) {
        self.host.advance(dt);
        let faults = self.world.step_all(dt, 50_000, &mut self.host);
        for f in faults {
            let key = format!("fault:{f}");
            if self.logged_once.insert(key) {
                eprintln!("scripts: {f}");
            }
        }
        let actions = self.host.apply_to_world(&mut self.world);
        for action in actions {
            match action {
                HostAction::ActorHidden { actor, hidden } => {
                    if let Some(a) = self.host.actors.get(&actor) {
                        if hidden {
                            self.hidden_actors.insert(a.name.clone());
                        } else {
                            self.hidden_actors.remove(&a.name);
                        }
                        if let Some(m) = cast
                            .iter_mut()
                            .find(|m| m.node.eq_ignore_ascii_case(&a.name))
                        {
                            m.hidden = hidden;
                        }
                        self.log_once(
                            format!("hide:{}:{hidden}", a.name),
                            format!("scripts: ActorHide({}, {hidden})", a.name),
                        );
                    }
                }
                HostAction::ActorMoved { actor, position } => {
                    if let Some(a) = self.host.actors.get(&actor) {
                        if let Some(m) = cast
                            .iter_mut()
                            .find(|m| m.node.eq_ignore_ascii_case(&a.name))
                        {
                            m.pos = position;
                        }
                    }
                }
                HostAction::PlaySfx { name, .. } => {
                    self.log_once(format!("sfx:{name}"), format!("scripts: PlaySfx({name:?})"));
                }
                HostAction::Speak { actor, line } => {
                    let who = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| a.name.as_str())
                        .unwrap_or("actor");
                    self.log_once(
                        format!("speak:{who}:{line}"),
                        format!("scripts: Speak({who}, {line:?})"),
                    );
                }
                HostAction::StartAction { actor, action } => {
                    let who = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "actor".into());
                    if let Some(m) = cast.iter_mut().find(|m| m.node.eq_ignore_ascii_case(&who)) {
                        m.set_motion(&action);
                    }
                    self.log_once(
                        format!("action:{who}:{action}"),
                        format!("scripts: StartAction({who}, {action:?})"),
                    );
                }
                HostAction::StartMotion { actor, motion } => {
                    let who = self
                        .host
                        .actors
                        .get(&actor)
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| "actor".into());
                    if let Some(m) = cast.iter_mut().find(|m| m.node.eq_ignore_ascii_case(&who)) {
                        m.set_motion(&motion);
                    }
                    self.log_once(
                        format!("motion:{who}:{motion}"),
                        format!("scripts: StartMotion({who}, {motion:?})"),
                    );
                }
                _ => {}
            }
        }
    }

    fn log_once(&mut self, key: String, msg: String) {
        if self.logged_once.insert(key) {
            self.actions_logged += 1;
            if self.on_screen_events.len() >= 8 {
                self.on_screen_events.remove(0);
            }
            self.on_screen_events.push(msg.clone());
            println!("{msg}");
        }
    }

    pub fn summary(&self) -> String {
        let (real, stub, unknown) = self.host.coverage();
        format!(
            "scripts: {} running, {} msgs, {} native calls (real={real}, stub={stub}, unknown={unknown}), parm={}/{}, {} hidden, {} actions",
            self.world.instances.len(),
            self.world.messages_delivered,
            real + stub + unknown,
            self.host.parm_hits,
            self.host.parm_hits + self.host.parm_misses,
            self.hidden_actors.len(),
            self.actions_logged
        )
    }
}
