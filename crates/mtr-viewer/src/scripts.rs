//! Optional `.sx` script runtime for levels (`--scripts`).

use std::collections::HashSet;
use std::path::Path;

use mtr_formats::sx::SxScript;
use mtr_vm::{HostAction, ScriptWorld, WorldHost};

use crate::{cast, music, scene};

pub struct ScriptRuntime {
    pub world: ScriptWorld,
    pub host: WorldHost,
    pub hidden_actors: HashSet<String>,
    pub actions_logged: usize,
    logged_once: HashSet<String>,
}

impl ScriptRuntime {
    /// Loads the level's `<level>.sx` (and any matching cast scripts) from `<game_root>/data/scripts/`.
    pub fn load_level(
        file: &Path,
        scene: &scene::Scene,
        cast: &[cast::CastMember],
    ) -> Option<Self> {
        let root = music::game_root(file)?;
        let stem = file.file_stem()?.to_string_lossy().into_owned();
        let mut world = ScriptWorld::default();
        let mut host = WorldHost::new(&stem);

        let mut loaded_names = Vec::new();
        let level_sx = root.join("data/scripts").join(format!("{stem}.sx"));
        if let Ok(bytes) = std::fs::read(&level_sx) {
            if let Ok(sx) = SxScript::parse(&bytes) {
                let h = world.spawn(&stem, &sx);
                host.register_actor(h, &stem, [0.0, 0.0, 0.0]);
                loaded_names.push(format!("{stem}.sx"));
            }
        }

        // Register scene placeholders so FindActorByInstanceName / ActorGetPosition resolve.
        let mut next_actor_handle = 1000u32;
        for p in &scene.placeholders {
            host.register_actor(next_actor_handle, &p.node, p.pos);
            next_actor_handle += 1;
        }

        // Spawn scripts for cast members if a matching .sx exists, and set Wilbur as avatar.
        let mut seen_scripts = HashSet::new();
        for member in cast {
            let pos = member.pos;
            host.register_actor(next_actor_handle, &member.node, pos);
            if member.node.eq_ignore_ascii_case("wilbur") {
                host.set_avatar(next_actor_handle);
            }
            next_actor_handle += 1;

            let key = member.node.to_ascii_lowercase();
            if !seen_scripts.insert(key.clone()) {
                continue;
            }
            let cand = root.join("data/scripts").join(format!("{key}.sx"));
            if let Ok(bytes) = std::fs::read(&cand) {
                if let Ok(sx) = SxScript::parse(&bytes) {
                    let h = world.spawn(&member.node, &sx);
                    host.register_actor(h, &member.node, pos);
                    loaded_names.push(format!("{key}.sx"));
                }
            }
        }

        if world.instances.is_empty() {
            println!("scripts: none found for {stem}");
            return None;
        }

        println!(
            "scripts: loaded {} ({}), {} actors registered",
            loaded_names.len(),
            loaded_names.join(", "),
            host.actors.len()
        );

        Some(Self {
            world,
            host,
            hidden_actors: HashSet::new(),
            actions_logged: 0,
            logged_once: HashSet::new(),
        })
    }

    pub fn step(&mut self, dt: f32) {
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
                        .map(|a| a.name.as_str())
                        .unwrap_or("actor");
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
                        .map(|a| a.name.as_str())
                        .unwrap_or("actor");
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
            println!("{msg}");
        }
    }

    pub fn summary(&self) -> String {
        let (real, stub, unknown) = self.host.coverage();
        format!(
            "scripts: {} running, {} native calls (real={real}, stub={stub}, unknown={unknown}), {} globals, {} actions",
            self.world.instances.len(),
            real + stub + unknown,
            self.host.globals.len(),
            self.actions_logged
        )
    }
}
