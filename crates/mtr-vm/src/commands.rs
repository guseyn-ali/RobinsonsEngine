//! `.AP` command blocks: engine-side actions attached to placed objects.
//!
//! Many `.AP` sections carry blocks of keys under a prefix such as `entrycmd`, `exitcmd_2`,
//! `interactcmd` or `initialcmd`:
//!
//! ```text
//! entrycmd/commandType=sendMsg        what to do (sendMsg, kill, visibilityOff, none, ...)
//! entrycmd/commandTarget=all          who it applies to (self, all, triggeringActor, otherActor)
//! entrycmd/instanceName=SomeNode      the actor for `otherActor`
//! entrycmd/message=SomeMessage        for sendMsg
//! entrycmd/commandDelayed=True        optional delay ...
//! entrycmd/commandDelay=0.5           ... in seconds
//! entrycmd/sub1=True                  sub-commands run after this one: `entrycmd/sub1/...`,
//! entrycmd/sub2=False                 then `sub2`, ... (only those set to True)
//! ```
//!
//! Scripts run a block with the native `ProcessCommand(prefix, triggeringActor)` (trigger
//! scripts such as `querytrigger.sx` and `walkintrigger.sx` do this on enter/exit). Blocks with
//! no script caller (`interactcmd`, `initialcmd`) are run by the host: see `WorldHost`.
//!
//! Evidence: key layout from a whole-install survey of all 27 `.AP` files (3,516 objects carry
//! command keys; sub-commands are numbered 1..=11; 514 of 515 `otherActor` commands name their
//! target in `instanceName`). The meaning of each `commandType` is inferred from its name and
//! from how scripts and messages chain together; see docs/vm.md.

use std::collections::BTreeMap;

use crate::Value;

/// Highest sub-command number seen in the game is 11; allow some headroom.
const MAX_SUBS: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub enum CmdTarget {
    SelfActor,
    All,
    TriggeringActor,
    OtherActor(String),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    /// `commandType` as written in the file (`sendMsg`, `kill`, `visibilityOff`, `none`, ...).
    pub kind: String,
    pub target: CmdTarget,
    pub message: Option<String>,
    pub data: Option<String>,
    /// Seconds to wait before running this command (0 when not delayed).
    pub delay: f32,
    /// Additional key/value fields directly under `<prefix>/` (lowercased keys).
    pub fields: BTreeMap<String, String>,
    pub subs: Vec<Command>,
}

fn get<'a>(params: &'a BTreeMap<String, Value>, key: &str) -> Option<&'a Value> {
    params.get(&key.to_ascii_lowercase())
}

fn get_str(params: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    get(params, key)
        .map(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn get_bool(params: &BTreeMap<String, Value>, key: &str) -> Option<bool> {
    get(params, key).map(|v| match v {
        Value::Str(s) => s.trim().eq_ignore_ascii_case("true") || s.trim() == "1",
        other => other.as_bool(),
    })
}

/// True if `params` contains any key of the block `prefix` (so the block exists).
pub fn has_block(params: &BTreeMap<String, Value>, prefix: &str) -> bool {
    let p = format!("{}/", prefix.to_ascii_lowercase());
    params
        .range(p.clone()..)
        .next()
        .is_some_and(|(k, _)| k.starts_with(&p))
}

/// Parses the command block at `prefix` (e.g. `entrycmd`, `entrycmd/sub1`). Returns `None`
/// when the block has no `commandType` and no sub-commands.
pub fn parse_command(params: &BTreeMap<String, Value>, prefix: &str) -> Option<Command> {
    let kind = get_str(params, &format!("{prefix}/commandType"));
    let mut subs = Vec::new();
    for n in 1..=MAX_SUBS {
        let flag_key = format!("{prefix}/sub{n}");
        match get_bool(params, &flag_key) {
            Some(true) => {
                if let Some(c) = parse_command(params, &flag_key) {
                    subs.push(c);
                }
            }
            Some(false) => {}
            None => break,
        }
    }
    if kind.is_none() && subs.is_empty() {
        return None;
    }
    let target = match get_str(params, &format!("{prefix}/commandTarget")) {
        None => CmdTarget::SelfActor,
        Some(t) => match t.to_ascii_lowercase().as_str() {
            "self" => CmdTarget::SelfActor,
            "all" => CmdTarget::All,
            "triggeringactor" => CmdTarget::TriggeringActor,
            "otheractor" => CmdTarget::OtherActor(
                get_str(params, &format!("{prefix}/instanceName")).unwrap_or_default(),
            ),
            _ => CmdTarget::Unknown(t),
        },
    };
    let delay = if get_bool(params, &format!("{prefix}/commandDelayed")).unwrap_or(false) {
        get_str(params, &format!("{prefix}/commandDelay"))
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0)
            .max(0.0)
    } else {
        0.0
    };
    let p_slash = format!("{}/", prefix.to_ascii_lowercase());
    let mut fields = BTreeMap::new();
    for (k, v) in params.range(p_slash.clone()..) {
        let Some(rest) = k.strip_prefix(&p_slash) else {
            break;
        };
        let head = rest.split('/').next().unwrap_or(rest);
        let is_sub = head
            .strip_prefix("sub")
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if !is_sub {
            fields.insert(rest.to_owned(), v.as_str().trim().to_owned());
        }
    }
    Some(Command {
        kind: kind.unwrap_or_else(|| "none".to_owned()),
        target,
        message: get_str(params, &format!("{prefix}/message")),
        data: get_str(params, &format!("{prefix}/data")),
        delay,
        fields,
        subs,
    })
}

impl Command {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.fields
            .get(&key.to_ascii_lowercase())
            .map(|s| s.as_str())
            .filter(|s| !s.is_empty())
    }

    pub fn f32(&self, key: &str) -> Option<f32> {
        let s = self.str(key)?;
        s.trim_end_matches(['f', 'F']).parse::<f32>().ok()
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        let s = self.str(key)?;
        if s.eq_ignore_ascii_case("true") || s == "1" {
            Some(true)
        } else if s.eq_ignore_ascii_case("false") || s == "0" {
            Some(false)
        } else {
            None
        }
    }

    pub fn i32(&self, key: &str) -> Option<i32> {
        let s = self.str(key)?;
        s.parse::<i32>().ok()
    }
    /// Every message this command (or its subs) sends with `sendMsg`.
    pub fn messages(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if self.kind.eq_ignore_ascii_case("sendmsg") {
            if let Some(m) = &self.message {
                out.push(m.as_str());
            }
        }
        for s in &self.subs {
            out.extend(s.messages());
        }
        out
    }
}

/// The interactable component (`AddComponent_Interactable=True`): an object the player can use
/// (press the interact key near it) to run its `interactcmd` block.
#[derive(Debug, Clone, PartialEq)]
pub struct Interactable {
    pub enabled: bool,
    pub once: bool,
    pub enable_message: Option<String>,
    pub disable_message: Option<String>,
    pub used: bool,
}

impl Interactable {
    pub fn from_params(params: &BTreeMap<String, Value>) -> Option<Self> {
        if !get_bool(params, "AddComponent_Interactable").unwrap_or(false) {
            return None;
        }
        Some(Self {
            enabled: get_bool(params, "interactInitialState").unwrap_or(true),
            once: get_bool(params, "interactOnce").unwrap_or(false),
            enable_message: get_str(params, "interactEnableMessage"),
            disable_message: get_str(params, "interactDisableMessage"),
            used: false,
        })
    }

    /// Applies a message to the component; returns true if its state changed.
    pub fn on_message(&mut self, msg: &str) -> bool {
        let before = self.enabled;
        if self
            .enable_message
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case(msg))
        {
            self.enabled = true;
        }
        if self
            .disable_message
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case(msg))
        {
            self.enabled = false;
        }
        before != self.enabled
    }

    pub fn usable(&self) -> bool {
        self.enabled && !(self.once && self.used)
    }
}

/// An `event<N>` block on a `.AP` actor (`messageEvent`, `proximity`, `health`).
#[derive(Debug, Clone, PartialEq)]
pub struct EventBlock {
    pub prefix: String,
    pub event_type: String,
    pub event_message: String,
    pub prox_actor: String,
    pub prox_dist: f32,
    pub once: bool,
    pub fired: bool,
    pub cmd: Command,
}

/// Parses `event1`..`event16` blocks from an actor's `.AP` parameters.
pub fn parse_event_blocks(params: &BTreeMap<String, Value>) -> Vec<EventBlock> {
    let mut out = Vec::new();
    for n in 1..=MAX_SUBS {
        let prefix = format!("event{n}");
        if !has_block(params, &prefix) {
            continue;
        }
        if !get_bool(params, &format!("{prefix}/enabled")).unwrap_or(true) {
            continue;
        }
        let Some(cmd) = parse_command(params, &prefix) else {
            continue;
        };
        let event_type = get_str(params, &format!("{prefix}/eventType"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let event_message = get_str(params, &format!("{prefix}/eventMessage")).unwrap_or_default();
        let prox_actor = get_str(params, &format!("{prefix}/proxInstanceName")).unwrap_or_default();
        let prox_dist = get_str(params, &format!("{prefix}/proxDistance"))
            .and_then(|s| s.trim_end_matches(['f', 'F']).parse::<f32>().ok())
            .unwrap_or(5.0);
        let once = get_bool(params, &format!("{prefix}/once")).unwrap_or(false);
        out.push(EventBlock {
            prefix,
            event_type,
            event_message,
            prox_actor,
            prox_dist,
            once,
            fired: false,
            cmd,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), Value::Str((*v).to_owned())))
            .collect()
    }

    #[test]
    fn parses_nested_subs_delay_and_targets() {
        let p = params(&[
            ("entrycmd/commandType", "none"),
            ("entrycmd/sub1", "True"),
            ("entrycmd/sub1/commandDelayed", "True"),
            ("entrycmd/sub1/commandDelay", "0.5"),
            ("entrycmd/sub1/commandType", "sendMsg"),
            ("entrycmd/sub1/commandTarget", "all"),
            ("entrycmd/sub1/message", "Go"),
            ("entrycmd/sub2", "False"),
            ("entrycmd/sub3", "True"),
            ("entrycmd/sub3/commandType", "visibilityOff"),
            ("entrycmd/sub3/commandTarget", "otherActor"),
            ("entrycmd/sub3/instanceName", "Door1"),
        ]);
        let c = parse_command(&p, "entrycmd").unwrap();
        assert_eq!(c.kind, "none");
        assert_eq!(c.subs.len(), 2);
        assert_eq!(c.subs[0].delay, 0.5);
        assert_eq!(c.subs[0].target, CmdTarget::All);
        assert_eq!(c.subs[1].target, CmdTarget::OtherActor("Door1".into()));
        assert_eq!(c.messages(), vec!["Go"]);
        assert!(has_block(&p, "entrycmd"));
        assert!(!has_block(&p, "exitcmd"));
        assert!(parse_command(&p, "exitcmd").is_none());
    }

    #[test]
    fn kill_defaults_and_interactable_messages() {
        let p = params(&[
            ("entrycmd/commandType", "kill"),
            ("entrycmd/commandTarget", "triggeringActor"),
            ("entrycmd/sub1", "False"),
            ("AddComponent_Interactable", "True"),
            ("interactInitialState", "False"),
            ("interactOnce", "True"),
            ("interactEnableMessage", "open_it"),
        ]);
        let c = parse_command(&p, "entrycmd").unwrap();
        assert_eq!(c.kind, "kill");
        assert_eq!(c.target, CmdTarget::TriggeringActor);
        assert!(c.subs.is_empty());

        let mut i = Interactable::from_params(&p).unwrap();
        assert!(!i.usable());
        assert!(!i.on_message("other"));
        assert!(i.on_message("OPEN_IT"));
        assert!(i.usable());
        i.used = true;
        assert!(!i.usable());
        assert!(Interactable::from_params(&params(&[])).is_none());
    }
}
