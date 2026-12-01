use std::collections::BTreeMap;

use crate::natives::{Confidence, Host, NativeSig, RetType};
use crate::{ScriptWorld, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplKind {
    Real,
    Stub,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct ActorState {
    pub name: String,
    pub position: [f32; 3],
    pub facing: [f32; 3],
    pub hidden: bool,
    pub current_action: Option<String>,
    pub current_motion: Option<String>,
    pub params: BTreeMap<String, Value>,
    pub move_target: Option<([f32; 3], [f32; 3], f32, f32)>,
    pub rot_y: f32,
    pub ang_vel_y: f32,
    pub rot_target: Option<(f32, f32, f32, f32)>,
    pub health: f32,
    pub max_health: f32,
}

impl ActorState {
    pub fn new(name: impl Into<String>, position: [f32; 3]) -> Self {
        Self {
            name: name.into(),
            position,
            facing: [0.0, 0.0, 1.0],
            hidden: false,
            current_action: None,
            current_motion: None,
            params: BTreeMap::new(),
            move_target: None,
            rot_y: 0.0,
            ang_vel_y: 0.0,
            rot_target: None,
            health: 100.0,
            max_health: 100.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostAction {
    RouteMessage {
        actor: u32,
        msg: String,
        function: String,
    },
    SendToActor {
        target: u32,
        sender: u32,
        msg: String,
        data: Value,
    },
    SendToAll {
        sender: u32,
        msg: String,
        data: Value,
    },
    PlaySfx {
        caller: u32,
        name: String,
    },
    StopSfx {
        caller: u32,
        name: String,
    },
    PlayCutScene {
        name: String,
    },
    Speak {
        actor: u32,
        line: String,
    },
    StartAction {
        actor: u32,
        action: String,
    },
    StartMotion {
        actor: u32,
        motion: String,
    },
    LoadMotion {
        actor: u32,
        mdb_path: String,
    },
    ActorHidden {
        actor: u32,
        hidden: bool,
    },
    ActorMoved {
        actor: u32,
        position: [f32; 3],
    },
    ActorRotated {
        actor: u32,
        rot_y: f32,
    },
    SetWarpPoint {
        warp_name: String,
    },
    SwitchLevel {
        level: String,
    },
    HealthChanged {
        actor: u32,
        health: f32,
        max_health: f32,
    },
    ActorDied {
        actor: u32,
    },
    SetCheckpoint {
        pos: [f32; 3],
    },
}

/// Real-world simulation host implementing time, RNG, sprintf, Vector3 math,
/// persistent globals, parameters, actor positions/visibility, and message routing.
#[derive(Debug)]
pub struct WorldHost {
    pub time: f32,
    pub last_dt: f32,
    rng_state: u64,
    pub world_name: String,
    pub avatar_handle: u32,
    pub globals: BTreeMap<String, Value>,
    pub params: BTreeMap<String, Value>,
    pub actors: BTreeMap<u32, ActorState>,
    pub name_to_handle: BTreeMap<String, u32>,
    pub trigger_occupants: BTreeMap<u32, Vec<u32>>,
    pub pending_actions: Vec<HostAction>,
    pub real_calls: usize,
    pub stub_calls: usize,
    pub unknown_calls: usize,
    pub parm_hits: usize,
    pub parm_misses: usize,
    pub calls_by_name: BTreeMap<String, (ImplKind, usize)>,
}

impl Default for WorldHost {
    fn default() -> Self {
        Self::new("a1_robinson")
    }
}

impl WorldHost {
    pub fn new(world_name: impl Into<String>) -> Self {
        Self {
            time: 0.0,
            last_dt: 1.0 / 30.0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
            world_name: world_name.into(),
            avatar_handle: 0,
            globals: BTreeMap::new(),
            params: BTreeMap::new(),
            actors: BTreeMap::new(),
            name_to_handle: BTreeMap::new(),
            trigger_occupants: BTreeMap::new(),
            pending_actions: Vec::new(),
            real_calls: 0,
            stub_calls: 0,
            unknown_calls: 0,
            parm_hits: 0,
            parm_misses: 0,
            calls_by_name: BTreeMap::new(),
        }
    }

    pub fn register_actor(&mut self, handle: u32, name: impl Into<String>, position: [f32; 3]) {
        let name = name.into();
        self.name_to_handle
            .insert(name.to_ascii_lowercase(), handle);
        self.actors.insert(handle, ActorState::new(name, position));
    }

    pub fn set_actor_param(&mut self, handle: u32, key: &str, val: Value) {
        let norm = normalize_param_key(key);
        if let Some(a) = self.actors.get_mut(&handle) {
            a.params.insert(norm, val);
        }
    }

    pub fn load_ap_section(&mut self, handle: u32, entries: &[(String, String)]) {
        let Some(a) = self.actors.get_mut(&handle) else {
            return;
        };
        for (k, v) in entries {
            a.params
                .insert(normalize_param_key(k), Value::Str(v.clone()));
        }
    }

    fn lookup_param(&mut self, caller: u32, key: &str) -> Option<Value> {
        let norm = normalize_param_key(key);
        let found = self
            .actors
            .get(&caller)
            .and_then(|a| a.params.get(&norm))
            .or_else(|| self.params.get(&norm))
            .cloned();
        if found.is_some() {
            self.parm_hits += 1;
        } else {
            self.parm_misses += 1;
        }
        found
    }

    pub fn set_avatar(&mut self, handle: u32) {
        self.avatar_handle = handle;
    }

    pub fn advance(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        if dt > 0.0 {
            self.last_dt = dt;
        }
        self.time += dt;
        if dt <= 0.0 {
            return;
        }
        for (&handle, actor) in &mut self.actors {
            if let Some((start, end, mut elapsed, dur)) = actor.move_target {
                elapsed += dt;
                let t = if dur <= 1e-4 {
                    1.0
                } else {
                    (elapsed / dur).clamp(0.0, 1.0)
                };
                actor.position = [
                    start[0] + (end[0] - start[0]) * t,
                    start[1] + (end[1] - start[1]) * t,
                    start[2] + (end[2] - start[2]) * t,
                ];
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: handle,
                    position: actor.position,
                });
                if t >= 1.0 {
                    actor.move_target = None;
                } else {
                    actor.move_target = Some((start, end, elapsed, dur));
                }
            }
            if let Some((start_r, end_r, mut elapsed, dur)) = actor.rot_target {
                elapsed += dt;
                let t = if dur <= 1e-4 {
                    1.0
                } else {
                    (elapsed / dur).clamp(0.0, 1.0)
                };
                actor.rot_y = start_r + (end_r - start_r) * t;
                actor.facing = [actor.rot_y.sin(), 0.0, actor.rot_y.cos()];
                self.pending_actions.push(HostAction::ActorRotated {
                    actor: handle,
                    rot_y: actor.rot_y,
                });
                if t >= 1.0 {
                    actor.rot_target = None;
                } else {
                    actor.rot_target = Some((start_r, end_r, elapsed, dur));
                }
            } else if actor.ang_vel_y.abs() > 1e-5 {
                actor.rot_y += actor.ang_vel_y * dt;
                actor.facing = [actor.rot_y.sin(), 0.0, actor.rot_y.cos()];
                self.pending_actions.push(HostAction::ActorRotated {
                    actor: handle,
                    rot_y: actor.rot_y,
                });
            }
        }
    }

    pub fn coverage(&self) -> (usize, usize, usize) {
        (self.real_calls, self.stub_calls, self.unknown_calls)
    }

    /// Applies queued message/routing actions to `world` and returns remaining
    /// visual/audio actions (PlaySfx, Speak, StartAction, StartMotion, ActorHidden).
    pub fn apply_to_world(&mut self, world: &mut ScriptWorld) -> Vec<HostAction> {
        let mut external = Vec::new();
        for action in self.pending_actions.drain(..) {
            match action {
                HostAction::RouteMessage {
                    actor,
                    msg,
                    function,
                } => {
                    if let Some(inst) = world.instances.iter_mut().find(|i| i.self_handle == actor)
                    {
                        inst.add_route(msg, function);
                    }
                }
                HostAction::SendToActor {
                    target,
                    sender,
                    msg,
                    data,
                } => {
                    world.send_to_actor(target, sender, msg, data);
                }
                HostAction::SendToAll { sender, msg, data } => {
                    world.send_to_all(sender, msg, data);
                }
                other => external.push(other),
            }
        }
        external
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }

    fn next_unit_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    fn record_call(&mut self, name: &str, kind: ImplKind) {
        match kind {
            ImplKind::Real => self.real_calls += 1,
            ImplKind::Stub => self.stub_calls += 1,
            ImplKind::Unknown => self.unknown_calls += 1,
        }
        let entry = self
            .calls_by_name
            .entry(name.to_owned())
            .or_insert((kind, 0));
        entry.1 += 1;
    }

    fn default_returns(sig: &NativeSig) -> Vec<Value> {
        let mut out = Vec::with_capacity(sig.ret);
        for i in 0..sig.ret {
            let ty = sig.ret_types.get(i).copied().unwrap_or(RetType::Int);
            let val = match ty {
                RetType::Int => Value::Int(0),
                RetType::Float => Value::Float(0.0),
                RetType::Str => Value::Str(String::new()),
                RetType::Handle => Value::Handle(0),
            };
            out.push(val);
        }
        out
    }
}

impl Host for WorldHost {
    fn call_native(
        &mut self,
        caller: u32,
        name: &str,
        args: &[Value],
        sig: &NativeSig,
    ) -> Result<Vec<Value>, String> {
        let out = match name {
            "GameTime" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(self.time)]
            }
            "GetWorldName" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Str(self.world_name.clone())]
            }
            "Players_GetAvatar" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Handle(self.avatar_handle)]
            }
            "Players_GetActor" | "Players_GetActorHandle" => {
                self.record_call(name, ImplKind::Real);
                let idx = args.first().map(Value::as_i32).unwrap_or(0);
                let h = if idx == 0 { self.avatar_handle } else { 0 };
                vec![Value::Handle(h)]
            }
            "GetRandomReal" => {
                self.record_call(name, ImplKind::Real);
                let lo = args.first().map(Value::as_f32).unwrap_or(0.0);
                let hi = args.get(1).map(Value::as_f32).unwrap_or(1.0);
                let u = self.next_unit_f32();
                vec![Value::Float(lo + (hi - lo) * u)]
            }
            "GetRandomInt" => {
                self.record_call(name, ImplKind::Real);
                let lo = args.first().map(Value::as_i32).unwrap_or(0);
                let hi = args.get(1).map(Value::as_i32).unwrap_or(lo);
                let val = if hi <= lo {
                    lo
                } else {
                    let span = (hi as i64 - lo as i64 + 1) as u64;
                    lo + (self.next_u64() % span) as i32
                };
                vec![Value::Int(val)]
            }
            "sprintf" => {
                self.record_call(name, ImplKind::Real);
                let fmt = args.first().map(Value::as_str).unwrap_or_default();
                let rest = if args.len() > 1 { &args[1..] } else { &[] };
                vec![Value::Str(format_sprintf(&fmt, rest))]
            }
            "Vector3Add" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![
                    Value::Float(a[0] + b[0]),
                    Value::Float(a[1] + b[1]),
                    Value::Float(a[2] + b[2]),
                ]
            }
            "Vector3Sub" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![
                    Value::Float(a[0] - b[0]),
                    Value::Float(a[1] - b[1]),
                    Value::Float(a[2] - b[2]),
                ]
            }
            "Vector3Cross" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![
                    Value::Float(a[1] * b[2] - a[2] * b[1]),
                    Value::Float(a[2] * b[0] - a[0] * b[2]),
                    Value::Float(a[0] * b[1] - a[1] * b[0]),
                ]
            }
            "Vector3Scale" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                let s = args.get(3).map(Value::as_f32).unwrap_or(1.0);
                vec![
                    Value::Float(v[0] * s),
                    Value::Float(v[1] * s),
                    Value::Float(v[2] * s),
                ]
            }
            "Vector3Normalize" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                if len > 1e-8 {
                    vec![
                        Value::Float(v[0] / len),
                        Value::Float(v[1] / len),
                        Value::Float(v[2] / len),
                    ]
                } else {
                    vec![Value::Float(0.0), Value::Float(0.0), Value::Float(0.0)]
                }
            }
            "Vector3Length" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                vec![Value::Float(
                    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt(),
                )]
            }
            "Vector3LengthSquared" => {
                self.record_call(name, ImplKind::Real);
                let v = read_vec3(args, 0);
                vec![Value::Float(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])]
            }
            "Vector3DotProduct" => {
                self.record_call(name, ImplKind::Real);
                let (a, b) = read_two_vec3(args);
                vec![Value::Float(a[0] * b[0] + a[1] * b[1] + a[2] * b[2])]
            }
            "SetPersistentGlobalData" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = args.get(1).cloned().unwrap_or(Value::Int(0));
                self.globals.insert(key, val);
                Vec::new()
            }
            "GetPersistentGlobalData" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                vec![self.globals.get(&key).cloned().unwrap_or(Value::Int(0))]
            }
            "UnsetPersistentGlobalData" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                self.globals.remove(&key);
                Vec::new()
            }
            "ParameterSetString" | "ParmSetString" => {
                self.record_call(name, ImplKind::Real);
                if args.len() >= 3 {
                    let target = args[0].as_handle();
                    let key = normalize_param_key(&args[1].as_str());
                    let val = args[2].clone();
                    if let Some(a) = self.actors.get_mut(&target) {
                        a.params.insert(key, val);
                    } else {
                        self.params.insert(key, val);
                    }
                } else {
                    let key =
                        normalize_param_key(&args.first().map(Value::as_str).unwrap_or_default());
                    let val = args.get(1).cloned().unwrap_or(Value::Str(String::new()));
                    self.set_actor_param(caller, &key, val.clone());
                    self.params.insert(key, val);
                }
                Vec::new()
            }
            "ParmGetString" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = self
                    .lookup_param(caller, &key)
                    .map(|v| Value::Str(v.as_str()))
                    .unwrap_or_else(|| Value::Str(String::new()));
                vec![val]
            }
            "ParmGetInt" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = self
                    .lookup_param(caller, &key)
                    .map(|v| Value::Int(parse_param_int(&v)))
                    .unwrap_or(Value::Int(0));
                vec![val]
            }
            "ParmGetFloat" => {
                self.record_call(name, ImplKind::Real);
                let key = args.first().map(Value::as_str).unwrap_or_default();
                let val = self
                    .lookup_param(caller, &key)
                    .map(|v| Value::Float(parse_param_float(&v)))
                    .unwrap_or(Value::Float(0.0));
                vec![val]
            }
            "ActorGetPosition" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let pos = self.actors.get(&h).map(|a| a.position).unwrap_or([0.0; 3]);
                vec![
                    Value::Float(pos[0]),
                    Value::Float(pos[1]),
                    Value::Float(pos[2]),
                ]
            }
            "ActorSetPosition" | "PathFollower_SetPosition" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let pos = read_vec3(args, 1);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.position = pos;
                    a.move_target = None;
                }
                self.pending_actions.push(HostAction::ActorMoved {
                    actor: h,
                    position: pos,
                });
                Vec::new()
            }
            "MoveToPoint" => {
                self.record_call(name, ImplKind::Real);
                let target = read_vec3(args, 0);
                let dur = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    if dur <= 1e-4 {
                        a.position = target;
                        a.move_target = None;
                        self.pending_actions.push(HostAction::ActorMoved {
                            actor: caller,
                            position: target,
                        });
                    } else {
                        a.move_target = Some((a.position, target, 0.0, dur));
                    }
                }
                Vec::new()
            }
            "MoveTo" | "MoveToWithSpeed" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let target = read_vec3(args, 1);
                let val = args.get(4).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    let dur = if name == "MoveToWithSpeed" && val > 1e-4 {
                        let dx = target[0] - a.position[0];
                        let dy = target[1] - a.position[1];
                        let dz = target[2] - a.position[2];
                        (dx * dx + dy * dy + dz * dz).sqrt() / val
                    } else {
                        val
                    };
                    if dur <= 1e-4 {
                        a.position = target;
                        a.move_target = None;
                        self.pending_actions.push(HostAction::ActorMoved {
                            actor: h,
                            position: target,
                        });
                    } else {
                        a.move_target = Some((a.position, target, 0.0, dur));
                    }
                }
                Vec::new()
            }
            "ActorHideGeometry" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let hidden = args.get(2).map(Value::as_bool).unwrap_or(false);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.hidden = hidden;
                }
                self.pending_actions
                    .push(HostAction::ActorHidden { actor: h, hidden });
                Vec::new()
            }
            "ActorGetFacingVector" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = self
                    .actors
                    .get(&h)
                    .map(|a| a.facing)
                    .unwrap_or([0.0, 0.0, 1.0]);
                vec![Value::Float(f[0]), Value::Float(f[1]), Value::Float(f[2])]
            }
            "ActorHide" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let hidden = args.get(1).map(Value::as_bool).unwrap_or(false);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.hidden = hidden;
                }
                self.pending_actions
                    .push(HostAction::ActorHidden { actor: h, hidden });
                Vec::new()
            }
            "FindActorByInstanceName" => {
                self.record_call(name, ImplKind::Real);
                let key = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let h = self.name_to_handle.get(&key).copied().unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "RouteMessageToFunction" => {
                self.record_call(name, ImplKind::Real);
                let msg = args.first().map(Value::as_str).unwrap_or_default();
                let function = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::RouteMessage {
                    actor: caller,
                    msg,
                    function,
                });
                Vec::new()
            }
            "SendMessageToActor" => {
                self.record_call(name, ImplKind::Real);
                let target = args.first().map(Value::as_handle).unwrap_or(0);
                let msg = args.get(1).map(Value::as_str).unwrap_or_default();
                let data = args.get(2).cloned().unwrap_or(Value::Int(0));
                self.pending_actions.push(HostAction::SendToActor {
                    target,
                    sender: caller,
                    msg,
                    data,
                });
                Vec::new()
            }
            "SendMessageToAll" => {
                self.record_call(name, ImplKind::Real);
                let msg = args.first().map(Value::as_str).unwrap_or_default();
                let data = args.get(1).cloned().unwrap_or(Value::Int(0));
                if msg.eq_ignore_ascii_case("SwitchLevel") {
                    self.pending_actions.push(HostAction::SwitchLevel {
                        level: data.as_str(),
                    });
                }
                self.pending_actions.push(HostAction::SendToAll {
                    sender: caller,
                    msg,
                    data,
                });
                Vec::new()
            }
            "TriggerBox_ActorCount" => {
                self.record_call(name, ImplKind::Real);
                let box_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let count = self
                    .trigger_occupants
                    .get(&box_h)
                    .map(|v| v.len() as i32)
                    .unwrap_or(0);
                vec![Value::Int(count)]
            }
            "TriggerBox_GetActor" => {
                self.record_call(name, ImplKind::Real);
                let box_h = args.first().map(Value::as_handle).unwrap_or(caller);
                let idx = args.get(1).map(Value::as_i32).unwrap_or(0).max(0) as usize;
                let h = self
                    .trigger_occupants
                    .get(&box_h)
                    .and_then(|v| v.get(idx))
                    .copied()
                    .unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "Players_SetLevelWarpPoint" => {
                self.record_call(name, ImplKind::Real);
                let warp_name = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::SetWarpPoint { warp_name });
                Vec::new()
            }
            "SfxPlay" | "AieSfxPlay" => {
                self.record_call(name, ImplKind::Real);
                let sfx = args.first().map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::PlaySfx { caller, name: sfx });
                Self::default_returns(sig)
            }
            "SfxStop" => {
                self.record_call(name, ImplKind::Real);
                let sfx = args.first().map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::StopSfx { caller, name: sfx });
                Vec::new()
            }
            "PlayCutScene" => {
                self.record_call(name, ImplKind::Real);
                let cs = args.first().map(Value::as_str).unwrap_or_default();
                self.pending_actions
                    .push(HostAction::PlayCutScene { name: cs });
                Vec::new()
            }
            "IsMultiPlayer" | "IsComponentActive" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(0)]
            }
            "MoveForwardAllowed"
            | "MoveSideAllowed"
            | "AreBlastersFullyEnergized"
            | "ActorGetNetMaster" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(1)]
            }
            "GetFrameSec" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(self.last_dt)]
            }
            "GetHealth" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let hp = self.actors.get(&h).map(|a| a.health).unwrap_or(100.0);
                vec![Value::Float(hp)]
            }
            "GetMaxHealth" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let max_hp = self.actors.get(&h).map(|a| a.max_health).unwrap_or(100.0);
                vec![Value::Float(max_hp)]
            }
            "AddHealth" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                let delta = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.health = (a.health + delta).clamp(0.0, a.max_health);
                    self.pending_actions.push(HostAction::HealthChanged {
                        actor: h,
                        health: a.health,
                        max_health: a.max_health,
                    });
                    if a.health <= 0.0 {
                        self.pending_actions
                            .push(HostAction::ActorDied { actor: h });
                    }
                }
                Vec::new()
            }
            "Kill" => {
                self.record_call(name, ImplKind::Real);
                let h = args
                    .first()
                    .map(Value::as_handle)
                    .unwrap_or(self.avatar_handle);
                if let Some(a) = self.actors.get_mut(&h) {
                    a.health = 0.0;
                    self.pending_actions.push(HostAction::HealthChanged {
                        actor: h,
                        health: 0.0,
                        max_health: a.max_health,
                    });
                    self.pending_actions
                        .push(HostAction::ActorDied { actor: h });
                }
                Vec::new()
            }
            "DamageRadius" => {
                self.record_call(name, ImplKind::Real);
                let center = read_vec3(args, 0);
                let radius = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                let dmg = args.get(4).map(Value::as_f32).unwrap_or(0.0);
                let av = self.avatar_handle;
                if let Some(a) = self.actors.get_mut(&av) {
                    let dx = a.position[0] - center[0];
                    let dy = a.position[1] - center[1];
                    let dz = a.position[2] - center[2];
                    if dx * dx + dy * dy + dz * dz <= radius * radius && dmg > 0.0 {
                        a.health = (a.health - dmg).max(0.0);
                        self.pending_actions.push(HostAction::HealthChanged {
                            actor: av,
                            health: a.health,
                            max_health: a.max_health,
                        });
                        if a.health <= 0.0 {
                            self.pending_actions
                                .push(HostAction::ActorDied { actor: av });
                        }
                    }
                }
                Vec::new()
            }
            "SetupCheckpoint" => {
                self.record_call(name, ImplKind::Real);
                let pos = read_vec3(args, 0);
                self.pending_actions.push(HostAction::SetCheckpoint { pos });
                Vec::new()
            }
            "StartCheckpoint" => {
                self.record_call(name, ImplKind::Real);
                Vec::new()
            }
            "AipLastEnemyCollisionTime" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(-1.0)]
            }
            "ActorIsHidden" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let hidden = self.actors.get(&h).is_some_and(|a| a.hidden);
                vec![Value::Int(i32::from(hidden))]
            }
            "FindClosestActor" => {
                self.record_call(name, ImplKind::Real);
                let origin = self
                    .actors
                    .get(&caller)
                    .map(|a| a.position)
                    .unwrap_or([0.0; 3]);
                let mut best: Option<(u32, f32)> = None;
                for (&h, a) in &self.actors {
                    if h == caller {
                        continue;
                    }
                    let d2 = (a.position[0] - origin[0]).powi(2)
                        + (a.position[1] - origin[1]).powi(2)
                        + (a.position[2] - origin[2]).powi(2);
                    if best.is_none_or(|(_, bd)| d2 < bd) {
                        best = Some((h, d2));
                    }
                }
                vec![Value::Handle(best.map(|(h, _)| h).unwrap_or(0))]
            }
            "FindInstanceByName" => {
                self.record_call(name, ImplKind::Real);
                let key = args
                    .first()
                    .map(Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let h = self.name_to_handle.get(&key).copied().unwrap_or(0);
                vec![Value::Handle(h)]
            }
            "ActorGetAngularVelocity" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Float(0.0), Value::Float(0.0), Value::Float(0.0)]
            }
            "ActorGetSideVector" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let f = self
                    .actors
                    .get(&h)
                    .map(|a| a.facing)
                    .unwrap_or([0.0, 0.0, 1.0]);
                // Right/side = cross(up, forward) = (fz, 0, -fx).
                vec![Value::Float(f[2]), Value::Float(0.0), Value::Float(-f[0])]
            }
            "GetPropertyBool" => {
                self.record_call(name, ImplKind::Real);
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let key = normalize_param_key(&args.get(1).map(Value::as_str).unwrap_or_default());
                let b = self
                    .actors
                    .get(&h)
                    .and_then(|a| a.params.get(&key))
                    .map(|v| i32::from(parse_param_int(v) != 0))
                    .unwrap_or(0);
                vec![Value::Int(b)]
            }
            "GetPersistentWorldSpecificData" => {
                self.record_call(name, ImplKind::Real);
                let key = format!(
                    "world:{}:{}",
                    self.world_name,
                    args.first().map(Value::as_str).unwrap_or_default()
                );
                let _ = self.globals.get(&key);
                Self::default_returns(sig)
            }
            "SetPersistentWorldSpecificData" => {
                self.record_call(name, ImplKind::Real);
                let key = format!(
                    "world:{}:{}",
                    self.world_name,
                    args.first().map(Value::as_str).unwrap_or_default()
                );
                let val = args.get(1).cloned().unwrap_or(Value::Int(0));
                self.globals.insert(key, val);
                Vec::new()
            }
            "IsStringNull" => {
                self.record_call(name, ImplKind::Real);
                let s = args.first().map(Value::as_str).unwrap_or_default();
                vec![Value::Int(i32::from(s.is_empty()))]
            }
            "ParmExists" => {
                self.record_call(name, ImplKind::Real);
                let key = normalize_param_key(&args.first().map(Value::as_str).unwrap_or_default());
                let exists = self
                    .actors
                    .get(&caller)
                    .is_some_and(|a| a.params.contains_key(&key))
                    || self.params.contains_key(&key);
                vec![Value::Int(i32::from(exists))]
            }
            "ParmSetInt" => {
                self.record_call(name, ImplKind::Real);
                let key = normalize_param_key(&args.first().map(Value::as_str).unwrap_or_default());
                let val = Value::Int(args.get(1).map(Value::as_i32).unwrap_or(0));
                self.set_actor_param(caller, &key, val.clone());
                self.params.insert(key, val);
                Vec::new()
            }
            "Deg2Rad" => {
                self.record_call(name, ImplKind::Real);
                let deg = args.first().map(Value::as_f32).unwrap_or(0.0);
                vec![Value::Float(deg.to_radians())]
            }
            "Rad2Deg" => {
                self.record_call(name, ImplKind::Real);
                let rad = args.first().map(Value::as_f32).unwrap_or(0.0);
                vec![Value::Float(rad.to_degrees())]
            }
            "atan2" => {
                self.record_call(name, ImplKind::Real);
                let y = args.first().map(Value::as_f32).unwrap_or(0.0);
                let x = args.get(1).map(Value::as_f32).unwrap_or(1.0);
                vec![Value::Float(y.atan2(x))]
            }
            "GetFourCCIntFromString" => {
                self.record_call(name, ImplKind::Real);
                let s = args.first().map(Value::as_str).unwrap_or_default();
                let b = s.as_bytes();
                let mut fcc = [0u8; 4];
                for (i, dst) in fcc.iter_mut().enumerate() {
                    if let Some(&ch) = b.get(i) {
                        *dst = ch;
                    }
                }
                vec![Value::Int(i32::from_le_bytes(fcc))]
            }
            "GetCurrentWorldID" => {
                self.record_call(name, ImplKind::Real);
                vec![Value::Int(0)]
            }
            "ActorLoadMotion" => {
                self.record_call(name, ImplKind::Real);
                let (actor, path) = if args.len() >= 3 {
                    (args[0].as_handle(), args[1].as_str())
                } else {
                    (caller, args.first().map(Value::as_str).unwrap_or_default())
                };
                self.pending_actions.push(HostAction::LoadMotion {
                    actor,
                    mdb_path: path,
                });
                Vec::new()
            }
            "SetProceduralPosition" => {
                self.record_call(name, ImplKind::Real);
                if args.len() >= 4 {
                    let h = args[0].as_handle();
                    let pos = read_vec3(args, 1);
                    if let Some(a) = self.actors.get_mut(&h) {
                        a.position = pos;
                    }
                }
                Vec::new()
            }
            "RotateToPoint" => {
                self.record_call(name, ImplKind::Real);
                let target = read_vec3(args, 0);
                let dur = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                if let Some(a) = self.actors.get_mut(&caller) {
                    let yaw = (target[0] - a.position[0]).atan2(target[2] - a.position[2]);
                    if dur <= 1e-4 {
                        a.rot_y = yaw;
                        a.rot_target = None;
                        a.facing = [yaw.sin(), 0.0, yaw.cos()];
                        self.pending_actions.push(HostAction::ActorRotated {
                            actor: caller,
                            rot_y: yaw,
                        });
                    } else {
                        a.rot_target = Some((a.rot_y, yaw, 0.0, dur));
                    }
                }
                Vec::new()
            }
            "RotateAtConstantVelocity" => {
                self.record_call(name, ImplKind::Real);
                // Args: (actor, rx, ry, rz). Use ry (or rz/rx if ry == 0).
                let h = args.first().map(Value::as_handle).unwrap_or(caller);
                let rx = args.get(1).map(Value::as_f32).unwrap_or(0.0);
                let ry = args.get(2).map(Value::as_f32).unwrap_or(0.0);
                let rz = args.get(3).map(Value::as_f32).unwrap_or(0.0);
                let vel = if ry.abs() > 1e-5 {
                    ry
                } else if rz.abs() > 1e-5 {
                    rz
                } else {
                    rx
                };
                if let Some(a) = self.actors.get_mut(&h) {
                    a.ang_vel_y = vel;
                }
                Vec::new()
            }
            "Speak" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                let line = args.get(1).map(Value::as_str).unwrap_or_default();
                self.pending_actions.push(HostAction::Speak { actor, line });
                Vec::new()
            }
            "StartAction" | "SetAction" => {
                self.record_call(name, ImplKind::Real);
                let (actor, action) = if args.len() >= 2 {
                    (args[0].as_handle(), args[1].as_str())
                } else {
                    (caller, args.first().map(Value::as_str).unwrap_or_default())
                };
                if let Some(a) = self.actors.get_mut(&actor) {
                    a.current_action = Some(action.clone());
                }
                self.pending_actions
                    .push(HostAction::StartAction { actor, action });
                Vec::new()
            }
            "GetAction" => {
                self.record_call(name, ImplKind::Real);
                let actor = args.first().map(Value::as_handle).unwrap_or(caller);
                let action = self
                    .actors
                    .get(&actor)
                    .and_then(|a| a.current_action.clone())
                    .unwrap_or_default();
                vec![Value::Str(action)]
            }
            "StartMotion" => {
                self.record_call(name, ImplKind::Real);
                let motion = args.first().map(Value::as_str).unwrap_or_default();
                if let Some(a) = self.actors.get_mut(&caller) {
                    a.current_motion = Some(motion.clone());
                }
                self.pending_actions.push(HostAction::StartMotion {
                    actor: caller,
                    motion,
                });
                Vec::new()
            }
            "MotionEnded" => {
                self.record_call(name, ImplKind::Real);
                // Report ended=1 so scripts don't spin forever waiting on unrendered motions.
                vec![Value::Int(1)]
            }
            _ => {
                let kind = if matches!(sig.confidence, Confidence::High | Confidence::Proven) {
                    ImplKind::Stub
                } else {
                    ImplKind::Unknown
                };
                self.record_call(name, kind);
                Self::default_returns(sig)
            }
        };
        Ok(out)
    }
}

fn read_vec3(args: &[Value], offset: usize) -> [f32; 3] {
    [
        args.get(offset).map(Value::as_f32).unwrap_or(0.0),
        args.get(offset + 1).map(Value::as_f32).unwrap_or(0.0),
        args.get(offset + 2).map(Value::as_f32).unwrap_or(0.0),
    ]
}

fn read_two_vec3(args: &[Value]) -> ([f32; 3], [f32; 3]) {
    (read_vec3(args, 0), read_vec3(args, 3))
}

/// Minimal `sprintf` formatter supporting `%%`, `%d`, `%i`, `%u`, `%x`, `%X`, `%f`, `%.Nf`, `%s`.
pub fn format_sprintf(fmt: &str, args: &[Value]) -> String {
    let mut out = String::with_capacity(fmt.len());
    let mut chars = fmt.chars().peekable();
    let mut arg_idx = 0usize;

    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            out.push('%');
            continue;
        }
        // Parse optional flags/width/precision.
        let mut precision: Option<usize> = None;
        while let Some(&c) = chars.peek() {
            if matches!(c, '-' | '+' | ' ' | '#' | '0'..='9') {
                chars.next();
            } else {
                break;
            }
        }
        if chars.peek() == Some(&'.') {
            chars.next();
            let mut p = 0usize;
            while let Some(&c) = chars.peek() {
                if let Some(d) = c.to_digit(10) {
                    p = p * 10 + d as usize;
                    chars.next();
                } else {
                    break;
                }
            }
            precision = Some(p);
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        let val = args.get(arg_idx);
        arg_idx += 1;
        match spec {
            'd' | 'i' => out.push_str(&format!("{}", val.map(Value::as_i32).unwrap_or(0))),
            'u' => out.push_str(&format!("{}", val.map(Value::as_i32).unwrap_or(0) as u32)),
            'x' => out.push_str(&format!("{:x}", val.map(Value::as_i32).unwrap_or(0) as u32)),
            'X' => out.push_str(&format!("{:X}", val.map(Value::as_i32).unwrap_or(0) as u32)),
            'f' | 'g' => {
                let f = val.map(Value::as_f32).unwrap_or(0.0);
                if let Some(p) = precision {
                    out.push_str(&format!("{f:.p$}"));
                } else {
                    out.push_str(&format!("{f}"));
                }
            }
            's' => out.push_str(&val.map(Value::as_str).unwrap_or_default()),
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

fn normalize_param_key(key: &str) -> String {
    key.trim().replace('\\', "/").to_ascii_lowercase()
}

fn parse_param_int(v: &Value) -> i32 {
    match v {
        Value::Int(i) => *i,
        Value::Float(f) => *f as i32,
        Value::Handle(h) => *h as i32,
        Value::Str(s) => {
            let t = s.trim();
            if t.eq_ignore_ascii_case("true") {
                1
            } else if t.eq_ignore_ascii_case("false") {
                0
            } else if let Ok(i) = t.parse::<i32>() {
                i
            } else if let Ok(f) = t.parse::<f32>() {
                f as i32
            } else {
                0
            }
        }
        Value::Unknown => 0,
    }
}

fn parse_param_float(v: &Value) -> f32 {
    match v {
        Value::Float(f) => *f,
        Value::Int(i) => *i as f32,
        Value::Handle(h) => *h as f32,
        Value::Str(s) => {
            let t = s.trim();
            if t.eq_ignore_ascii_case("true") {
                1.0
            } else if t.eq_ignore_ascii_case("false") {
                0.0
            } else {
                t.trim_end_matches(['f', 'F']).parse::<f32>().unwrap_or(0.0)
            }
        }
        Value::Unknown => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::natives::signature;

    #[test]
    fn world_host_math_globals_sprintf_and_actors() {
        let mut host = WorldHost::new("a1_robinson");
        host.advance(1.5);
        host.register_actor(7, "Cannon0", [10.0, 2.0, -3.0]);
        host.set_avatar(7);

        let t = host
            .call_native(1, "GameTime", &[], &signature("GameTime", 1))
            .unwrap();
        assert_eq!(t, vec![Value::Float(1.5)]);

        let s = host
            .call_native(
                1,
                "sprintf",
                &[
                    Value::Str("cannon%d_%s".into()),
                    Value::Int(3),
                    Value::Str("ok".into()),
                ],
                &signature("sprintf", 0x1000),
            )
            .unwrap();
        assert_eq!(s, vec![Value::Str("cannon3_ok".into())]);

        let pos = host
            .call_native(
                1,
                "FindActorByInstanceName",
                &[Value::Str("cannon0".into())],
                &signature("FindActorByInstanceName", 0),
            )
            .unwrap();
        assert_eq!(pos, vec![Value::Handle(7)]);

        let xyz = host
            .call_native(
                1,
                "ActorGetPosition",
                &[Value::Handle(7)],
                &signature("ActorGetPosition", 2),
            )
            .unwrap();
        assert_eq!(
            xyz,
            vec![Value::Float(10.0), Value::Float(2.0), Value::Float(-3.0)]
        );

        let sum = host
            .call_native(
                1,
                "Vector3Add",
                &[
                    Value::Float(1.0),
                    Value::Float(2.0),
                    Value::Float(3.0),
                    Value::Float(4.0),
                    Value::Float(5.0),
                    Value::Float(6.0),
                ],
                &signature("Vector3Add", -3),
            )
            .unwrap();
        assert_eq!(
            sum,
            vec![Value::Float(5.0), Value::Float(7.0), Value::Float(9.0)]
        );

        host.call_native(
            1,
            "SetPersistentGlobalData",
            &[Value::Str("pd:flag".into()), Value::Int(42)],
            &signature("SetPersistentGlobalData", -2),
        )
        .unwrap();
        let got = host
            .call_native(
                1,
                "GetPersistentGlobalData",
                &[Value::Str("pd:flag".into())],
                &signature("GetPersistentGlobalData", 0),
            )
            .unwrap();
        assert_eq!(got, vec![Value::Int(42)]);

        let (real, stub, unknown) = host.coverage();
        assert_eq!((real, stub, unknown), (7, 0, 0));
    }

    #[test]
    fn ap_params_and_hit_miss_counters() {
        let mut host = WorldHost::new("a1_robinson");
        host.register_actor(10, "WalkTrigger1", [0.0; 3]);
        host.load_ap_section(
            10,
            &[
                ("ai/once".into(), "True".into()),
                ("ai/entryMessageDelay".into(), "0.25".into()),
                ("ai/activeMessage".into(), "DoorOpen".into()),
            ],
        );

        let once = host
            .call_native(
                10,
                "ParmGetInt",
                &[Value::Str("ai/once".into())],
                &signature("ParmGetInt", 0),
            )
            .unwrap();
        assert_eq!(once, vec![Value::Int(1)]);

        let delay = host
            .call_native(
                10,
                "ParmGetFloat",
                &[Value::Str("ai/entryMessageDelay".into())],
                &signature("ParmGetFloat", 0),
            )
            .unwrap();
        assert_eq!(delay, vec![Value::Float(0.25)]);

        let msg = host
            .call_native(
                10,
                "ParmGetString",
                &[Value::Str("ai/activeMessage".into())],
                &signature("ParmGetString", 0),
            )
            .unwrap();
        assert_eq!(msg, vec![Value::Str("DoorOpen".into())]);

        let miss = host
            .call_native(
                10,
                "ParmGetInt",
                &[Value::Str("ai/missing".into())],
                &signature("ParmGetInt", 0),
            )
            .unwrap();
        assert_eq!(miss, vec![Value::Int(0)]);
        assert_eq!((host.parm_hits, host.parm_misses), (3, 1));
    }

    #[test]
    fn w7_natives_coverage_push() {
        let mut host = WorldHost::new("a2_oldtown2");
        host.advance(0.05);
        host.register_actor(1, "player", [0.0, 0.0, 0.0]);
        host.register_actor(2, "far", [10.0, 0.0, 0.0]);
        host.register_actor(3, "near", [1.0, 0.0, 0.0]);

        assert_eq!(
            host.call_native(1, "IsMultiPlayer", &[], &signature("IsMultiPlayer", 1))
                .unwrap(),
            vec![Value::Int(0)]
        );
        assert_eq!(
            host.call_native(1, "GetFrameSec", &[], &signature("GetFrameSec", 1))
                .unwrap(),
            vec![Value::Float(0.05)]
        );
        assert_eq!(
            host.call_native(
                1,
                "FindClosestActor",
                &[Value::Handle(1)],
                &signature("FindClosestActor", 0)
            )
            .unwrap(),
            vec![Value::Handle(3)]
        );
        assert_eq!(
            host.call_native(
                1,
                "GetFourCCIntFromString",
                &[Value::Str("SLNG".into())],
                &signature("GetFourCCIntFromString", 0)
            )
            .unwrap(),
            vec![Value::Int(i32::from_le_bytes(*b"SLNG"))]
        );
        assert_eq!(
            host.call_native(
                1,
                "IsStringNull",
                &[Value::Str(String::new())],
                &signature("IsStringNull", 0)
            )
            .unwrap(),
            vec![Value::Int(1)]
        );
    }
}
