//! Per-model key/value properties: `.dbl` chunk `0x209` (levels only).
//!
//! ```text
//! Flat sequence of NUL-terminated ASCII `(key, value)` string pairs, padded at the
//! end with NUL bytes to 16-byte alignment. Each record begins with:
//!   "instance_index\0" "<decimal u32>\0"
//! followed by key/value pairs for that instance (in all 25 shipped chunks:
//! `texture_transform_*` properties).
//! ```

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PropsError {
    #[error("unterminated string at {offset:#x}")]
    UnterminatedString { offset: usize },
    #[error("dangling key without value: {key:?}")]
    DanglingKey { key: String },
    #[error("property {key:?} appeared before any instance_index")]
    MissingInstanceIndex { key: String },
    #[error("invalid instance_index {0:?}")]
    InvalidInstanceIndex(String),
    #[error("non-ASCII byte at {offset:#x}")]
    NonAscii { offset: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelProps {
    pub instance_index: u32,
    pub entries: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropsChunk {
    pub records: Vec<ModelProps>,
}

impl PropsChunk {
    pub fn parse(data: &[u8]) -> Result<Self, PropsError> {
        let mut records: Vec<ModelProps> = Vec::new();
        let mut pos = 0usize;

        while pos < data.len() {
            if data[pos] == 0 {
                // Trailing NUL alignment padding.
                if data[pos..].iter().all(|&b| b == 0) {
                    break;
                }
                pos += 1;
                continue;
            }
            let (key, next) = read_cstr(data, pos)?;
            pos = next;
            if pos >= data.len() {
                return Err(PropsError::DanglingKey { key });
            }
            let (val, next) = read_cstr(data, pos)?;
            pos = next;

            if key == "instance_index" {
                let idx = val
                    .parse::<u32>()
                    .map_err(|_| PropsError::InvalidInstanceIndex(val.clone()))?;
                records.push(ModelProps {
                    instance_index: idx,
                    entries: Vec::new(),
                });
            } else {
                let Some(cur) = records.last_mut() else {
                    return Err(PropsError::MissingInstanceIndex { key });
                };
                cur.entries.push((key, val));
            }
        }

        Ok(Self { records })
    }
}

fn read_cstr(data: &[u8], start: usize) -> Result<(String, usize), PropsError> {
    let Some(rel) = data[start..].iter().position(|&b| b == 0) else {
        return Err(PropsError::UnterminatedString { offset: start });
    };
    let slice = &data[start..start + rel];
    if let Some((i, _)) = slice.iter().enumerate().find(|(_, b)| !b.is_ascii()) {
        return Err(PropsError::NonAscii { offset: start + i });
    }
    let s = std::str::from_utf8(slice).unwrap().to_owned();
    Ok((s, start + rel + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_pair(buf: &mut Vec<u8>, k: &str, v: &str) {
        buf.extend_from_slice(k.as_bytes());
        buf.push(0);
        buf.extend_from_slice(v.as_bytes());
        buf.push(0);
    }

    #[test]
    fn parses_synthetic_props_with_padding() {
        let mut bytes = Vec::new();
        push_pair(&mut bytes, "instance_index", "0");
        push_pair(&mut bytes, "texture_transform_enable", "True");
        push_pair(&mut bytes, "texture_transform_uvel", "-0.05");
        push_pair(&mut bytes, "instance_index", "4");
        push_pair(&mut bytes, "texture_transform_rot", "0.");
        while bytes.len() % 16 != 0 {
            bytes.push(0);
        }

        let parsed = PropsChunk::parse(&bytes).unwrap();
        assert_eq!(parsed.records.len(), 2);
        assert_eq!(parsed.records[0].instance_index, 0);
        assert_eq!(
            parsed.records[0].entries,
            vec![
                ("texture_transform_enable".into(), "True".into()),
                ("texture_transform_uvel".into(), "-0.05".into()),
            ]
        );
        assert_eq!(parsed.records[1].instance_index, 4);
        assert_eq!(
            parsed.records[1].entries,
            vec![("texture_transform_rot".into(), "0.".into())]
        );
    }

    #[test]
    fn rejects_dangling_key_and_missing_instance_index() {
        assert!(matches!(
            PropsChunk::parse(b"texture_transform_enable\0True\0"),
            Err(PropsError::MissingInstanceIndex { .. })
        ));
        assert!(matches!(
            PropsChunk::parse(b"instance_index\x000\x00dangling_key\x00"),
            Err(PropsError::DanglingKey { .. })
        ));
    }
}
