//! Compiled `.var` library (`VLIB`, e.g. `data/var/weapons/weapons.lib`, F16).
//!
//! Layout (little-endian):
//!
//! ```text
//! Header (0x18 bytes):
//!   0x00 [u8; 4]  magic          b"VLIB"
//!   0x04 u32      version        0x100 in shipped file
//!   0x08 u32      record_count   number of records in the records block
//!   0x0C u32      records_size   byte size of the records block
//!   0x10 u32      key_count      number of NUL-terminated strings in the key table
//!   0x14 u32      keys_size      byte size of the key table
//!
//! Records block (0x18 .. 0x18 + records_size), record_count × record:
//!   0x00 u16      record_len     bytes following this u16
//!   0x02 cstr     path           original .var path (e.g. "var/weapons/weapon0.var")
//!   ...  fields   back to back until end of record:
//!     u16 tag:    key_idx = tag & 0x0FFF, value_type = tag >> 12
//!       0 -> u8   (1 B: bool / small enum)
//!       1 -> i16  (2 B)
//!       2 -> i32  (4 B)
//!       3 -> f32  (4 B)
//!       4 -> cstr (NUL-terminated Latin-1 string)
//!       6 -> [u8; 3] (RGB colour)
//!       7 -> [u8; 4] (RGBA colour)
//!       8 -> [f32; 3] (Vec3)
//!
//! Key table (0x18 + records_size .. EOF, keys_size bytes):
//!   key_count × NUL-terminated ASCII/Latin-1 key names.
//! ```

use thiserror::Error;

pub const HEADER_SIZE: usize = 0x18;
pub const EXPECTED_VERSION: u32 = 0x100;

#[derive(Debug, Error)]
pub enum VarLibError {
    #[error("file too small ({len} bytes, need at least {need})")]
    TooSmall { len: usize, need: usize },
    #[error("bad magic {0:?} (expected b\"VLIB\")")]
    BadMagic([u8; 4]),
    #[error("unexpected version {0:#x} (expected {EXPECTED_VERSION:#x})")]
    BadVersion(u32),
    #[error("section lengths overflow file size {actual} (expected {expected})")]
    SizeMismatch { expected: usize, actual: usize },
    #[error("record {index} overruns records block at {offset:#x}")]
    RecordOverrun { index: usize, offset: usize },
    #[error("unterminated string at {offset:#x}")]
    UnterminatedString { offset: usize },
    #[error("key index {key_idx} out of range (key_count {key_count})")]
    BadKeyIndex { key_idx: usize, key_count: usize },
    #[error("unknown field value type {vtype:#x} at {offset:#x}")]
    UnknownValueType { vtype: u8, offset: usize },
    #[error("key table ended with {actual} strings, header declared {expected}")]
    KeyCountMismatch { expected: usize, actual: usize },
}

#[derive(Debug, Clone, PartialEq)]
pub enum VarValue {
    U8(u8),
    I16(i16),
    I32(i32),
    F32(f32),
    Str(String),
    Rgb([u8; 3]),
    Rgba([u8; 4]),
    Vec3([f32; 3]),
}

impl VarValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            VarValue::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match *self {
            VarValue::F32(v) => Some(v),
            VarValue::U8(v) => Some(f32::from(v)),
            VarValue::I16(v) => Some(f32::from(v)),
            VarValue::I32(v) => Some(v as f32),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match *self {
            VarValue::U8(v) => Some(i32::from(v)),
            VarValue::I16(v) => Some(i32::from(v)),
            VarValue::I32(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VarRecord {
    pub path: String,
    pub fields: Vec<(String, VarValue)>,
}

impl VarRecord {
    pub fn get(&self, key: &str) -> Option<&VarValue> {
        self.fields
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(VarValue::as_str)
    }

    pub fn get_f32(&self, key: &str) -> Option<f32> {
        self.get(key).and_then(VarValue::as_f32)
    }

    pub fn get_i32(&self, key: &str) -> Option<i32> {
        self.get(key).and_then(VarValue::as_i32)
    }
}

#[derive(Debug, Clone)]
pub struct VarLib {
    pub version: u32,
    pub keys: Vec<String>,
    pub records: Vec<VarRecord>,
    pub bytes_accounted: usize,
}

fn read_u16(d: &[u8], off: usize) -> Result<u16, VarLibError> {
    let b: [u8; 2] = d
        .get(off..off + 2)
        .ok_or(VarLibError::TooSmall {
            len: d.len(),
            need: off + 2,
        })?
        .try_into()
        .unwrap();
    Ok(u16::from_le_bytes(b))
}

fn read_u32(d: &[u8], off: usize) -> Result<u32, VarLibError> {
    let b: [u8; 4] = d
        .get(off..off + 4)
        .ok_or(VarLibError::TooSmall {
            len: d.len(),
            need: off + 4,
        })?
        .try_into()
        .unwrap();
    Ok(u32::from_le_bytes(b))
}

fn read_cstr(d: &[u8], off: usize, end: usize) -> Result<(String, usize), VarLibError> {
    let slice = d
        .get(off..end)
        .ok_or(VarLibError::TooSmall { len: d.len(), need: end })?;
    let rel = slice
        .iter()
        .position(|&b| b == 0)
        .ok_or(VarLibError::UnterminatedString { offset: off })?;
    let s = slice[..rel].iter().map(|&b| b as char).collect();
    Ok((s, off + rel + 1))
}

impl VarLib {
    pub fn parse(data: &[u8]) -> Result<Self, VarLibError> {
        if data.len() < HEADER_SIZE {
            return Err(VarLibError::TooSmall {
                len: data.len(),
                need: HEADER_SIZE,
            });
        }
        let magic: [u8; 4] = data[0..4].try_into().unwrap();
        if &magic != b"VLIB" {
            return Err(VarLibError::BadMagic(magic));
        }
        let version = read_u32(data, 0x04)?;
        if version != EXPECTED_VERSION {
            return Err(VarLibError::BadVersion(version));
        }
        let record_count = read_u32(data, 0x08)? as usize;
        let records_size = read_u32(data, 0x0C)? as usize;
        let key_count = read_u32(data, 0x10)? as usize;
        let keys_size = read_u32(data, 0x14)? as usize;

        let keys_start = HEADER_SIZE
            .checked_add(records_size)
            .ok_or(VarLibError::SizeMismatch {
                expected: usize::MAX,
                actual: data.len(),
            })?;
        let total = keys_start
            .checked_add(keys_size)
            .ok_or(VarLibError::SizeMismatch {
                expected: usize::MAX,
                actual: data.len(),
            })?;
        if total != data.len() {
            return Err(VarLibError::SizeMismatch {
                expected: total,
                actual: data.len(),
            });
        }

        let mut keys = Vec::with_capacity(key_count);
        let mut kpos = keys_start;
        while kpos < total {
            let (s, next) = read_cstr(data, kpos, total)?;
            keys.push(s);
            kpos = next;
        }
        if keys.len() != key_count {
            return Err(VarLibError::KeyCountMismatch {
                expected: key_count,
                actual: keys.len(),
            });
        }

        let mut records = Vec::with_capacity(record_count);
        let mut rpos = HEADER_SIZE;
        for index in 0..record_count {
            if rpos + 2 > keys_start {
                return Err(VarLibError::RecordOverrun {
                    index,
                    offset: rpos,
                });
            }
            let rlen = read_u16(data, rpos)? as usize;
            let rec_start = rpos + 2;
            let rec_end = rec_start + rlen;
            if rec_end > keys_start {
                return Err(VarLibError::RecordOverrun {
                    index,
                    offset: rec_end,
                });
            }
            let (path, mut at) = read_cstr(data, rec_start, rec_end)?;
            let mut fields = Vec::new();
            while at < rec_end {
                let tag = read_u16(data, at)?;
                at += 2;
                let key_idx = (tag & 0x0FFF) as usize;
                let vtype = (tag >> 12) as u8;
                let key = keys
                    .get(key_idx)
                    .ok_or(VarLibError::BadKeyIndex {
                        key_idx,
                        key_count: keys.len(),
                    })?
                    .clone();
                let val = match vtype {
                    0 => {
                        let b = *data.get(at).ok_or(VarLibError::RecordOverrun {
                            index,
                            offset: at,
                        })?;
                        at += 1;
                        VarValue::U8(b)
                    }
                    1 => {
                        if at + 2 > rec_end {
                            return Err(VarLibError::RecordOverrun { index, offset: at });
                        }
                        let v = read_u16(data, at)? as i16;
                        at += 2;
                        VarValue::I16(v)
                    }
                    2 => {
                        if at + 4 > rec_end {
                            return Err(VarLibError::RecordOverrun { index, offset: at });
                        }
                        let v = read_u32(data, at)? as i32;
                        at += 4;
                        VarValue::I32(v)
                    }
                    3 => {
                        if at + 4 > rec_end {
                            return Err(VarLibError::RecordOverrun { index, offset: at });
                        }
                        let v = f32::from_bits(read_u32(data, at)?);
                        at += 4;
                        VarValue::F32(v)
                    }
                    4 => {
                        let (s, next) = read_cstr(data, at, rec_end)?;
                        at = next;
                        VarValue::Str(s)
                    }
                    6 => {
                        let rgb: [u8; 3] = data
                            .get(at..at + 3)
                            .and_then(|s| (at + 3 <= rec_end).then_some(s))
                            .ok_or(VarLibError::RecordOverrun { index, offset: at })?
                            .try_into()
                            .unwrap();
                        at += 3;
                        VarValue::Rgb(rgb)
                    }
                    7 => {
                        let rgba: [u8; 4] = data
                            .get(at..at + 4)
                            .and_then(|s| (at + 4 <= rec_end).then_some(s))
                            .ok_or(VarLibError::RecordOverrun { index, offset: at })?
                            .try_into()
                            .unwrap();
                        at += 4;
                        VarValue::Rgba(rgba)
                    }
                    8 => {
                        if at + 12 > rec_end {
                            return Err(VarLibError::RecordOverrun { index, offset: at });
                        }
                        let x = f32::from_bits(read_u32(data, at)?);
                        let y = f32::from_bits(read_u32(data, at + 4)?);
                        let z = f32::from_bits(read_u32(data, at + 8)?);
                        at += 12;
                        VarValue::Vec3([x, y, z])
                    }
                    _ => return Err(VarLibError::UnknownValueType { vtype, offset: at - 2 }),
                };
                fields.push((key, val));
            }
            records.push(VarRecord { path, fields });
            rpos = rec_end;
        }
        if rpos != keys_start {
            return Err(VarLibError::SizeMismatch {
                expected: rpos,
                actual: keys_start,
            });
        }

        Ok(Self {
            version,
            keys,
            records,
            bytes_accounted: data.len(),
        })
    }

    /// Finds a record by its `class` and `name` fields (case-insensitive).
    pub fn find_by_class_name(&self, class: &str, name: &str) -> Option<&VarRecord> {
        self.records.iter().find(|r| {
            r.get_str("class")
                .is_some_and(|c| c.eq_ignore_ascii_case(class))
                && r.get_str("name")
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
    }

    /// Extracts typed weapon/gadget definitions for Wilbur's gadgets from `weapons.lib`.
    pub fn player_weapons(&self) -> Vec<WeaponDef> {
        let specs = [
            ("chargeglove1", "cb1"),
            ("chargeglove1alt", "cb2"),
            ("havoc1", "havoc1"),
            ("havoc2", "havoc2"),
            ("disassembler1", "disbeam1"),
            ("scannerSweep", "scannerSweep"),
        ];
        let mut out = Vec::new();
        for (wname, pname) in specs {
            let Some(w) = self.find_by_class_name("blaster", wname) else {
                continue;
            };
            let proj_name = w.get_str("projectile").unwrap_or(pname);
            let proj = self
                .records
                .iter()
                .find(|r| {
                    r.get_str("name").is_some_and(|n| n.eq_ignore_ascii_case(proj_name))
                        && r.get_str("class").is_some_and(|c| !c.eq_ignore_ascii_case("blaster") && !c.eq_ignore_ascii_case("expfx"))
                });
            let spawned_probe = proj
                .and_then(|p| p.get_str("spawnProjectile"))
                .and_then(|sp| self.find_by_class_name("msgprobe", sp));

            let speed = proj.and_then(|p| p.get_f32("launchSpeed")).unwrap_or(0.0);
            let fuse = proj
                .and_then(|p| p.get_f32("fuse").or_else(|| p.get_f32("duration")))
                .unwrap_or(0.0);
            let range = proj
                .and_then(|p| p.get_f32("range"))
                .or_else(|| spawned_probe.and_then(|sp| sp.get_f32("maxRange")))
                .unwrap_or(speed * fuse);
            let damage = proj.and_then(|p| p.get_f32("damage")).unwrap_or(0.0);
            let damage_radius = proj.and_then(|p| p.get_f32("damageRadius")).unwrap_or(0.0);
            let max_bounces = proj.and_then(|p| p.get_i32("maxBounces")).unwrap_or(0);

            out.push(WeaponDef {
                id: wname.to_owned(),
                display_name: w.get_str("displayName").unwrap_or(wname).to_owned(),
                type_cc: w.get_str("typeCC").unwrap_or("").to_owned(),
                projectile: proj_name.to_owned(),
                rate_of_fire: w.get_f32("rateOfFire").unwrap_or(0.5),
                speed,
                fuse,
                range,
                damage,
                damage_radius,
                max_bounces,
                fire_sound: w.get_str("fireSound").unwrap_or("").to_owned(),
                live_sound: proj
                    .and_then(|p| p.get_str("liveSound"))
                    .unwrap_or("")
                    .to_owned(),
                impact_sound: proj
                    .and_then(|p| p.get_str("collideOverrideSound"))
                    .unwrap_or("")
                    .to_owned(),
                live_particle: proj
                    .and_then(|p| p.get_str("liveParticleEmitter"))
                    .unwrap_or("")
                    .to_owned(),
                impact_particle: proj
                    .and_then(|p| p.get_str("collideOverrideParticle"))
                    .unwrap_or("")
                    .to_owned(),
                impact_message: spawned_probe
                    .and_then(|sp| sp.get_str("message"))
                    .unwrap_or("")
                    .to_owned(),
            });
        }
        out
    }

    /// Looks up any weapon or area-of-effect record by `name` (case-insensitive) for enemy `Aiw*`.
    pub fn lookup_weapon(&self, name: &str) -> Option<AiWeaponSpec> {
        let rec = self
            .records
            .iter()
            .find(|r| r.get_str("name").is_some_and(|n| n.eq_ignore_ascii_case(name)))?;
        let proj_name = rec.get_str("projectile").unwrap_or("");
        let proj = (!proj_name.is_empty())
            .then(|| {
                self.records
                    .iter()
                    .find(|p| p.get_str("name").is_some_and(|n| n.eq_ignore_ascii_case(proj_name)))
            })
            .flatten()
            .unwrap_or(rec);
        // Defaults for missing keys (fuse 2 s, damage 25, rate of fire 0.75 s) are guesses.
        Some(AiWeaponSpec {
            name: name.to_owned(),
            speed: proj.get("launchSpeed").map_or(0.0, launch_speed),
            fuse: proj
                .get_f32("fuse")
                .or_else(|| proj.get_f32("duration"))
                .or_else(|| proj.get_f32("lifetime"))
                .unwrap_or(2.0),
            damage: proj.get_f32("damage").unwrap_or(25.0),
            radius: proj.get_f32("damageRadius").unwrap_or(0.0),
            rate_of_fire: rec.get_f32("rateOfFire").unwrap_or(0.75).max(0.1),
            hit_reaction: proj.get_i32("hitReaction").unwrap_or(0),
            sound: rec
                .get_str("fireSound")
                .or_else(|| proj.get_str("collideOverrideSound"))
                .unwrap_or("")
                .to_owned(),
            particle: proj
                .get_str("collideOverrideParticle")
                .or_else(|| proj.get_str("liveParticleEmitter"))
                .unwrap_or("")
                .to_owned(),
            model: proj.get_str("inAirModel").unwrap_or("").to_owned(),
        })
    }
}

/// `launchSpeed` is one number, or for `widget` projectiles (Gaston's meatballs) a vector whose
/// third part is the forward speed; the compiler packs small whole vectors into three bytes.
fn launch_speed(v: &VarValue) -> f32 {
    match *v {
        VarValue::Vec3([_, _, z]) => z,
        VarValue::Rgb([_, _, z]) => f32::from(z),
        ref other => other.as_f32().unwrap_or(0.0),
    }
}

/// Weapon or AOE parameters extracted from `weapons.lib` for AI `Aiw*` natives.
#[derive(Debug, Clone)]
pub struct AiWeaponSpec {
    pub name: String,
    pub speed: f32,
    pub fuse: f32,
    pub damage: f32,
    pub radius: f32,
    pub rate_of_fire: f32,
    pub hit_reaction: i32,
    pub sound: String,
    pub particle: String,
    /// The model a shot flies as (`inAirModel`, in `data_dx/weapons`), or empty.
    pub model: String,
}

/// Typed player gadget/weapon definition extracted from `weapons.lib`.
#[derive(Debug, Clone)]
pub struct WeaponDef {
    pub id: String,
    pub display_name: String,
    pub type_cc: String,
    pub projectile: String,
    pub rate_of_fire: f32,
    pub speed: f32,
    pub fuse: f32,
    pub range: f32,
    pub damage: f32,
    pub damage_radius: f32,
    pub max_bounces: i32,
    pub fire_sound: String,
    pub live_sound: String,
    pub impact_sound: String,
    pub live_particle: String,
    pub impact_particle: String,
    pub impact_message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_vlib() {
        let keys_block = b"name\0damage\0speed\0color\0vel\0";
        let mut rec = Vec::new();
        rec.extend_from_slice(b"var/weapons/test.var\0");
        // key 0 ("name"), type 4 (cstr)
        rec.extend_from_slice(&(4u16 << 12).to_le_bytes());
        rec.extend_from_slice(b"cb1\0");
        // key 1 ("damage"), type 0 (u8)
        rec.extend_from_slice(&1u16.to_le_bytes());
        rec.push(5);
        // key 2 ("speed"), type 3 (f32)
        rec.extend_from_slice(&((3u16 << 12) | 2).to_le_bytes());
        rec.extend_from_slice(&12.5f32.to_le_bytes());
        // key 3 ("color"), type 6 (rgb)
        rec.extend_from_slice(&((6u16 << 12) | 3).to_le_bytes());
        rec.extend_from_slice(&[10, 20, 30]);
        // key 4 ("vel"), type 8 (vec3)
        rec.extend_from_slice(&((8u16 << 12) | 4).to_le_bytes());
        for f in [1.0f32, 2.0, 3.0] {
            rec.extend_from_slice(&f.to_le_bytes());
        }

        let mut recs_block = Vec::new();
        recs_block.extend_from_slice(&(rec.len() as u16).to_le_bytes());
        recs_block.extend_from_slice(&rec);

        let mut buf = Vec::new();
        buf.extend_from_slice(b"VLIB");
        buf.extend_from_slice(&EXPECTED_VERSION.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(recs_block.len() as u32).to_le_bytes());
        buf.extend_from_slice(&5u32.to_le_bytes());
        buf.extend_from_slice(&(keys_block.len() as u32).to_le_bytes());
        buf.extend_from_slice(&recs_block);
        buf.extend_from_slice(keys_block);

        let lib = VarLib::parse(&buf).unwrap();
        assert_eq!(lib.bytes_accounted, buf.len());
        assert_eq!(lib.records.len(), 1);
        let r = &lib.records[0];
        assert_eq!(r.path, "var/weapons/test.var");
        assert_eq!(r.get_str("name"), Some("cb1"));
        assert_eq!(r.get_i32("damage"), Some(5));
        assert_eq!(r.get_f32("speed"), Some(12.5));
        assert_eq!(r.get("color"), Some(&VarValue::Rgb([10, 20, 30])));
        assert_eq!(r.get("vel"), Some(&VarValue::Vec3([1.0, 2.0, 3.0])));
    }

    #[test]
    fn widget_launch_speed_is_the_forward_part() {
        assert_eq!(launch_speed(&VarValue::Rgb([0, 0, 10])), 10.0);
        assert_eq!(launch_speed(&VarValue::Vec3([0.0, 1.0, 17.5])), 17.5);
        assert_eq!(launch_speed(&VarValue::F32(8.0)), 8.0);
    }

    #[test]
    fn rejects_bad_magic_and_truncated() {
        assert!(matches!(VarLib::parse(b"NOPE"), Err(VarLibError::TooSmall { .. })));
        let mut bad = vec![0u8; HEADER_SIZE];
        bad[0..4].copy_from_slice(b"NOPE");
        assert!(matches!(VarLib::parse(&bad), Err(VarLibError::BadMagic(_))));
    }
}
