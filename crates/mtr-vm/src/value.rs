//! Runtime values for the `.sx` script VM.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i32),
    Float(f32),
    Str(String),
    /// Actor or object handle (`0` = null).
    Handle(u32),
    Unknown,
}

impl Value {
    pub fn as_bool(&self) -> bool {
        match self {
            Self::Int(v) => *v != 0,
            Self::Float(v) => *v != 0.0,
            Self::Str(s) => !s.is_empty(),
            Self::Handle(h) => *h != 0,
            Self::Unknown => false,
        }
    }

    pub fn as_i32(&self) -> i32 {
        match self {
            Self::Int(v) => *v,
            Self::Float(v) => *v as i32,
            Self::Handle(h) => *h as i32,
            Self::Str(_) | Self::Unknown => 0,
        }
    }

    pub fn as_f32(&self) -> f32 {
        match self {
            Self::Float(v) => *v,
            Self::Int(v) => *v as f32,
            Self::Handle(h) => *h as f32,
            Self::Str(_) | Self::Unknown => 0.0,
        }
    }

    pub fn as_handle(&self) -> u32 {
        match self {
            Self::Handle(h) => *h,
            Self::Int(v) => (*v).max(0) as u32,
            Self::Float(v) => (*v).max(0.0) as u32,
            Self::Str(_) | Self::Unknown => 0,
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Int(v) => v.to_string(),
            Self::Float(v) => v.to_string(),
            Self::Handle(h) => format!("handle({h})"),
            Self::Unknown => String::new(),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(v) => write!(f, "{v}"),
            Self::Float(v) => write!(f, "{v}"),
            Self::Str(s) => write!(f, "{s:?}"),
            Self::Handle(h) => write!(f, "handle({h:#x})"),
            Self::Unknown => write!(f, "<unknown>"),
        }
    }
}
