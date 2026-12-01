//! `.dba` ("DOMS") sound bank parser and WAV encoder.
//!
//! Each `.dba` file is a `.dbl` container holding one chunk of kind `0x0302`
//! whose payload is a `DOMS` block. Self-relative pointers inside `DOMS`
//! resolve as `(field_offset + 1) + signed_delta`.

use crate::dbl::{Dbl, CHUNK_HEADER_SIZE};
use thiserror::Error;

const DBA_CHUNK_KIND: u16 = 0x0302;
const DOMS_HEADER_LEN: usize = 40;
const WAVE_TABLE_REL: usize = 0x48;
const WAVE_ENTRY_LEN: usize = 16;
const CUE_ENTRY_LEN: usize = 20;
const SOUND_ENTRY_LEN: usize = 20;
const WAVE_FORMAT_HEADER_LEN: usize = 20;

#[derive(Debug, Error)]
pub enum SoundError {
    #[error("file too short for .dba DOMS header")]
    TooShort,
    #[error("missing DOMS magic at 0x60")]
    BadMagic,
    #[error("out-of-bounds offset {0:#x}")]
    OutOfBounds(usize),
    #[error("invalid self-relative pointer at {offset:#x} (target {target})")]
    BadPointer { offset: usize, target: isize },
    #[error("unterminated string at {0:#x}")]
    UnterminatedString(usize),
    #[error("unsupported wave format tag {format_tag} ({bits_per_sample} bits)")]
    UnsupportedFormat {
        format_tag: u16,
        bits_per_sample: u16,
    },
    #[error("sound not found: {0}")]
    SoundNotFound(String),
    #[error("wave index {0} out of range")]
    WaveIndexOutOfRange(usize),
    #[error("invalid emitter/zone chunk header or size")]
    InvalidChunk,
}

#[derive(Debug, Clone)]
pub struct SoundEmitter {
    pub sound_name: String,
    pub position: [f32; 3],
    pub radius: f32,
    pub volume: f32,
    pub min_distance: f32,
}

#[derive(Debug, Clone)]
pub struct SoundZone {
    pub name: String,
    pub half_extents: [f32; 3],
    pub position: [f32; 3],
    pub rotation: [[f32; 3]; 3],
}

#[derive(Debug, Clone)]
pub struct WaveEntry {
    pub offset: u32,
    pub size: u32,
    pub looping: bool,
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub avg_bytes_per_sec: u32,
    pub block_align: u16,
    pub bits_per_sample: u16,
    pub pcm_offset: usize,
    pub pcm_len: usize,
}

impl WaveEntry {
    pub fn duration_secs(&self) -> f32 {
        if self.avg_bytes_per_sec == 0 {
            0.0
        } else {
            self.pcm_len as f32 / self.avg_bytes_per_sec as f32
        }
    }
}

#[derive(Debug, Clone)]
pub struct CueEntry {
    pub name: String,
    pub wave_index: usize,
    pub flags: u32,
    pub pitch_or_pan: u32,
}

#[derive(Debug, Clone)]
pub struct SoundEntry {
    pub name: String,
    pub cue_indices: Vec<usize>,
    pub flags1: u32,
    pub flags2: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PointerStats {
    pub total: usize,
    pub exact_string_starts: usize,
    pub exact_table_entries: usize,
}

#[derive(Debug, Clone)]
pub struct DbaBank {
    pub version: u32,
    pub wave_data_offset: usize,
    pub wave_data_size: usize,
    pub waves: Vec<WaveEntry>,
    pub cues: Vec<CueEntry>,
    pub sounds: Vec<SoundEntry>,
    pub pointer_stats: PointerStats,
}

fn read_u16(data: &[u8], off: usize) -> Result<u16, SoundError> {
    let bytes: [u8; 2] = data
        .get(off..off + 2)
        .ok_or(SoundError::OutOfBounds(off))?
        .try_into()
        .map_err(|_| SoundError::OutOfBounds(off))?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32(data: &[u8], off: usize) -> Result<u32, SoundError> {
    let bytes: [u8; 4] = data
        .get(off..off + 4)
        .ok_or(SoundError::OutOfBounds(off))?
        .try_into()
        .map_err(|_| SoundError::OutOfBounds(off))?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_i32(data: &[u8], off: usize) -> Result<i32, SoundError> {
    let bytes: [u8; 4] = data
        .get(off..off + 4)
        .ok_or(SoundError::OutOfBounds(off))?
        .try_into()
        .map_err(|_| SoundError::OutOfBounds(off))?;
    Ok(i32::from_le_bytes(bytes))
}

fn resolve_ptr(data: &[u8], ptr_off: usize) -> Result<usize, SoundError> {
    let delta = read_i32(data, ptr_off)? as isize;
    let target = (ptr_off as isize) + 1 + delta;
    if target < 0 || (target as usize) >= data.len() {
        return Err(SoundError::BadPointer {
            offset: ptr_off,
            target,
        });
    }
    Ok(target as usize)
}

fn read_cstr(data: &[u8], off: usize) -> Result<String, SoundError> {
    let slice = data.get(off..).ok_or(SoundError::OutOfBounds(off))?;
    let end = slice
        .iter()
        .position(|&b| b == 0)
        .ok_or(SoundError::UnterminatedString(off))?;
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

impl DbaBank {
    pub fn parse(data: &[u8]) -> Result<Self, SoundError> {
        let dbl = Dbl::parse(data).map_err(|_| SoundError::TooShort)?;
        let chunk = dbl
            .chunks
            .iter()
            .find(|c| c.kind == DBA_CHUNK_KIND)
            .ok_or(SoundError::BadMagic)?;
        let doms_offset = chunk.offset + CHUNK_HEADER_SIZE;
        if chunk.data.len() < DOMS_HEADER_LEN {
            return Err(SoundError::TooShort);
        }
        if &data[doms_offset..doms_offset + 4] != b"DOMS" {
            return Err(SoundError::BadMagic);
        }
        let version = read_u32(data, doms_offset + 4)?;
        let wave_count = read_u32(data, doms_offset + 8)? as usize;
        let cue_count = read_u32(data, doms_offset + 12)? as usize;
        let sound_count = read_u32(data, doms_offset + 16)? as usize;
        let wave_rel = read_u32(data, doms_offset + 32)? as usize;
        let wave_data_size = read_u32(data, doms_offset + 36)? as usize;

        let wave_data_offset = doms_offset + wave_rel;
        if wave_data_offset.saturating_add(wave_data_size) > data.len() {
            return Err(SoundError::OutOfBounds(
                wave_data_offset.saturating_add(wave_data_size),
            ));
        }

        let wave_tbl = doms_offset + WAVE_TABLE_REL;
        let cue_tbl = wave_tbl
            .checked_add(wave_count * WAVE_ENTRY_LEN + 4)
            .ok_or(SoundError::OutOfBounds(wave_tbl))?;
        let sound_tbl = cue_tbl
            .checked_add(cue_count * CUE_ENTRY_LEN)
            .ok_or(SoundError::OutOfBounds(cue_tbl))?;
        let cue_list_start = sound_tbl + sound_count * SOUND_ENTRY_LEN;
        if cue_list_start > data.len() {
            return Err(SoundError::OutOfBounds(sound_tbl));
        }

        let mut waves = Vec::with_capacity(wave_count);
        for i in 0..wave_count {
            let ent = wave_tbl + i * WAVE_ENTRY_LEN;
            let woff = read_u32(data, ent + 4)?;
            let wsize = read_u32(data, ent + 8)?;
            let looping = read_u32(data, ent + 12)? != 0;
            let hdr_off = wave_data_offset + woff as usize;
            if hdr_off + WAVE_FORMAT_HEADER_LEN > data.len()
                || (wsize as usize) < WAVE_FORMAT_HEADER_LEN
                || hdr_off + wsize as usize > data.len()
            {
                return Err(SoundError::OutOfBounds(hdr_off));
            }
            let format_tag = read_u16(data, hdr_off)?;
            let channels = read_u16(data, hdr_off + 2)?;
            let sample_rate = read_u32(data, hdr_off + 4)?;
            let avg_bytes_per_sec = read_u32(data, hdr_off + 8)?;
            let block_align = read_u16(data, hdr_off + 12)?;
            let bits_per_sample = read_u16(data, hdr_off + 14)?;
            let pcm_offset = hdr_off + WAVE_FORMAT_HEADER_LEN;
            let pcm_len = wsize as usize - WAVE_FORMAT_HEADER_LEN;
            waves.push(WaveEntry {
                offset: woff,
                size: wsize,
                looping,
                format_tag,
                channels,
                sample_rate,
                avg_bytes_per_sec,
                block_align,
                bits_per_sample,
                pcm_offset,
                pcm_len,
            });
        }

        let mut pointer_stats = PointerStats::default();
        let mut cues = Vec::with_capacity(cue_count);
        for i in 0..cue_count {
            let ent = cue_tbl + i * CUE_ENTRY_LEN;
            let name_off = resolve_ptr(data, ent)?;
            pointer_stats.total += 1;
            if data.get(name_off.wrapping_sub(1)) == Some(&0) || name_off > cue_list_start {
                pointer_stats.exact_string_starts += 1;
            }
            let name = read_cstr(data, name_off)?;
            let wave_field_off = resolve_ptr(data, ent + 4)?;
            pointer_stats.total += 1;
            // `wave_field_off` points to the `offset` field (+4) inside a 16-byte WaveEntry.
            let wave_base = wave_tbl + 4;
            if wave_field_off < wave_base
                || !(wave_field_off - wave_base).is_multiple_of(WAVE_ENTRY_LEN)
            {
                return Err(SoundError::BadPointer {
                    offset: ent + 4,
                    target: wave_field_off as isize,
                });
            }
            let wave_index = (wave_field_off - wave_base) / WAVE_ENTRY_LEN;
            if wave_index >= wave_count {
                return Err(SoundError::WaveIndexOutOfRange(wave_index));
            }
            pointer_stats.exact_table_entries += 1;
            let flags = read_u32(data, ent + 8)?;
            let pitch_or_pan = read_u32(data, ent + 12)?;
            cues.push(CueEntry {
                name,
                wave_index,
                flags,
                pitch_or_pan,
            });
        }

        let mut sounds = Vec::with_capacity(sound_count);
        for i in 0..sound_count {
            let ent = sound_tbl + i * SOUND_ENTRY_LEN;
            let name_off = resolve_ptr(data, ent)?;
            pointer_stats.total += 1;
            if data.get(name_off.wrapping_sub(1)) == Some(&0) {
                pointer_stats.exact_string_starts += 1;
            }
            let name = read_cstr(data, name_off)?;
            let n_cues = read_u32(data, ent + 4)? as usize;
            let flags1 = read_u32(data, ent + 8)?;
            let flags2 = read_u32(data, ent + 12)?;
            let mut cue_indices = Vec::with_capacity(n_cues);
            if n_cues > 0 {
                let list_off = resolve_ptr(data, ent + 16)?;
                pointer_stats.total += 1;
                if list_off >= cue_list_start && (list_off - cue_list_start).is_multiple_of(4) {
                    pointer_stats.exact_table_entries += 1;
                }
                for k in 0..n_cues {
                    let cue_off = resolve_ptr(data, list_off + k * 4)?;
                    pointer_stats.total += 1;
                    if cue_off < cue_tbl || !(cue_off - cue_tbl).is_multiple_of(CUE_ENTRY_LEN) {
                        return Err(SoundError::BadPointer {
                            offset: list_off + k * 4,
                            target: cue_off as isize,
                        });
                    }
                    let cue_idx = (cue_off - cue_tbl) / CUE_ENTRY_LEN;
                    if cue_idx >= cue_count {
                        return Err(SoundError::BadPointer {
                            offset: list_off + k * 4,
                            target: cue_off as isize,
                        });
                    }
                    pointer_stats.exact_table_entries += 1;
                    cue_indices.push(cue_idx);
                }
            }
            sounds.push(SoundEntry {
                name,
                cue_indices,
                flags1,
                flags2,
            });
        }

        Ok(Self {
            version,
            wave_data_offset,
            wave_data_size,
            waves,
            cues,
            sounds,
            pointer_stats,
        })
    }

    pub fn find_sound(&self, name: &str) -> Option<&SoundEntry> {
        self.sounds
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    pub fn find_cue(&self, name: &str) -> Option<&CueEntry> {
        self.cues.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn decode_wave_pcm(&self, data: &[u8], wave_idx: usize) -> Result<Vec<i16>, SoundError> {
        let wave = self
            .waves
            .get(wave_idx)
            .ok_or(SoundError::WaveIndexOutOfRange(wave_idx))?;
        if wave.format_tag != 1 || wave.bits_per_sample != 16 {
            return Err(SoundError::UnsupportedFormat {
                format_tag: wave.format_tag,
                bits_per_sample: wave.bits_per_sample,
            });
        }
        let pcm_bytes = data
            .get(wave.pcm_offset..wave.pcm_offset + wave.pcm_len)
            .ok_or(SoundError::OutOfBounds(wave.pcm_offset))?;
        let mut samples = Vec::with_capacity(pcm_bytes.len() / 2);
        for chunk in pcm_bytes.as_chunks::<2>().0 {
            samples.push(i16::from_le_bytes(*chunk));
        }
        Ok(samples)
    }

    pub fn decode_sound_pcm(
        &self,
        data: &[u8],
        name: &str,
    ) -> Result<(&WaveEntry, Vec<i16>), SoundError> {
        let wave_idx = if let Some(snd) = self.find_sound(name) {
            let cue_idx = *snd
                .cue_indices
                .first()
                .ok_or_else(|| SoundError::SoundNotFound(name.to_string()))?;
            self.cues[cue_idx].wave_index
        } else if let Some(cue) = self.find_cue(name) {
            cue.wave_index
        } else {
            return Err(SoundError::SoundNotFound(name.to_string()));
        };
        let samples = self.decode_wave_pcm(data, wave_idx)?;
        Ok((&self.waves[wave_idx], samples))
    }
}

fn read_f32(data: &[u8], off: usize) -> Result<f32, SoundError> {
    let bits = read_u32(data, off)?;
    Ok(f32::from_bits(bits))
}

fn read_fixed_cstr(data: &[u8], off: usize, max_len: usize) -> Result<String, SoundError> {
    let slice = data
        .get(off..off + max_len)
        .ok_or(SoundError::OutOfBounds(off))?;
    let end = slice.iter().position(|&b| b == 0).unwrap_or(max_len);
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

/// Parse a `.dbl` chunk `0x600` (ambient sound emitters: 8-byte header + N * 128-byte records).
pub fn parse_emitters_chunk(payload: &[u8]) -> Result<Vec<SoundEmitter>, SoundError> {
    if payload.len() < 8 {
        return Err(SoundError::TooShort);
    }
    let count = read_u16(payload, 0)? as usize;
    let rec_size = read_u32(payload, 4)? as usize;
    if rec_size < 0x44 || 8 + count * rec_size != payload.len() {
        return Err(SoundError::InvalidChunk);
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = 8 + i * rec_size;
        let sound_name = read_fixed_cstr(payload, base + 4, 32)?;
        let position = [
            read_f32(payload, base + 0x2c)?,
            read_f32(payload, base + 0x30)?,
            read_f32(payload, base + 0x34)?,
        ];
        let radius = read_f32(payload, base + 0x38)?;
        let volume = read_f32(payload, base + 0x44)?;
        let min_distance = read_f32(payload, base + 0x48)?;
        out.push(SoundEmitter {
            sound_name,
            position,
            radius,
            volume,
            min_distance,
        });
    }
    Ok(out)
}

/// Parse a `.dbl` chunk `0x601` (sound reverb zones: 8-byte header + N * 192-byte records).
pub fn parse_sound_zones_chunk(payload: &[u8]) -> Result<Vec<SoundZone>, SoundError> {
    if payload.len() < 8 {
        return Err(SoundError::TooShort);
    }
    let count = read_u16(payload, 0)? as usize;
    let rec_size = read_u32(payload, 4)? as usize;
    if rec_size < 0x60 || 8 + count * rec_size != payload.len() {
        return Err(SoundError::InvalidChunk);
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = 8 + i * rec_size;
        let half_extents = [
            read_f32(payload, base + 0x0c)?,
            read_f32(payload, base + 0x10)?,
            read_f32(payload, base + 0x14)?,
        ];
        let position = [
            read_f32(payload, base + 0x18)?,
            read_f32(payload, base + 0x1c)?,
            read_f32(payload, base + 0x20)?,
        ];
        let rotation = [
            [
                read_f32(payload, base + 0x24)?,
                read_f32(payload, base + 0x28)?,
                read_f32(payload, base + 0x2c)?,
            ],
            [
                read_f32(payload, base + 0x30)?,
                read_f32(payload, base + 0x34)?,
                read_f32(payload, base + 0x38)?,
            ],
            [
                read_f32(payload, base + 0x3c)?,
                read_f32(payload, base + 0x40)?,
                read_f32(payload, base + 0x44)?,
            ],
        ];
        let name = read_fixed_cstr(payload, base + 0x48, 32)?;
        out.push(SoundZone {
            name,
            half_extents,
            position,
            rotation,
        });
    }
    Ok(out)
}

/// Encode 16-bit PCM samples into a standard RIFF/WAVE file in memory.
pub fn write_wav(samples: &[i16], sample_rate: u32, channels: u16) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let byte_rate = sample_rate * channels as u32 * 2;
    let block_align = channels * 2;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_ptr(buf: &mut [u8], ptr_off: usize, target: usize) {
        let delta = target as isize - (ptr_off as isize + 1);
        buf[ptr_off..ptr_off + 4].copy_from_slice(&(delta as i32).to_le_bytes());
    }

    fn build_synthetic_dba() -> Vec<u8> {
        let doms_offset = 0x60usize;
        let wave_tbl = doms_offset + WAVE_TABLE_REL; // 0xa8
        let cue_tbl = wave_tbl + WAVE_ENTRY_LEN + 4; // 0xbc
        let sound_tbl = cue_tbl + CUE_ENTRY_LEN; // 0xd0
        let cue_list_off = sound_tbl + SOUND_ENTRY_LEN; // 0xe4
        let str_cue_off = cue_list_off + 4; // 0xe8
        let cue_name = b"beep_cue\0";
        let str_snd_off = str_cue_off + cue_name.len();
        let snd_name = b"beep\0";
        let wave_data_off = str_snd_off + snd_name.len();
        let pcm = [100i16, -200, 300, -400];
        let wave_size = WAVE_FORMAT_HEADER_LEN + pcm.len() * 2;
        let total_len = wave_data_off + wave_size;
        let chunk_data_size = (total_len - doms_offset) as u32;

        let mut buf = vec![0u8; total_len];
        // DBL file header (0x20 bytes)
        buf[0..4].copy_from_slice(&0x30u32.to_le_bytes());
        buf[8..10].copy_from_slice(b"DB");
        buf[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes());
        buf[0x18..0x1c].copy_from_slice(&1u32.to_le_bytes());
        buf[0x1c..0x20].copy_from_slice(&chunk_data_size.to_le_bytes());
        // DBL chunk header (0x40 bytes at 0x20..0x60)
        buf[0x20..0x22].copy_from_slice(&DBA_CHUNK_KIND.to_le_bytes());
        buf[0x22..0x24].copy_from_slice(&10u16.to_le_bytes());
        buf[0x24..0x28].copy_from_slice(&chunk_data_size.to_le_bytes());
        buf[0x28..0x2a].copy_from_slice(&2u16.to_le_bytes());
        buf[0x2a..0x2e].copy_from_slice(b"DOMS");

        buf[doms_offset..doms_offset + 4].copy_from_slice(b"DOMS");
        buf[doms_offset + 4..doms_offset + 8].copy_from_slice(&0x1005u32.to_le_bytes());
        buf[doms_offset + 8..doms_offset + 12].copy_from_slice(&1u32.to_le_bytes());
        buf[doms_offset + 12..doms_offset + 16].copy_from_slice(&1u32.to_le_bytes());
        buf[doms_offset + 16..doms_offset + 20].copy_from_slice(&1u32.to_le_bytes());
        let wave_rel = (wave_data_off - doms_offset) as u32;
        buf[doms_offset + 32..doms_offset + 36].copy_from_slice(&wave_rel.to_le_bytes());
        buf[doms_offset + 36..doms_offset + 40].copy_from_slice(&(wave_size as u32).to_le_bytes());

        // Wave entry 0
        buf[wave_tbl + 4..wave_tbl + 8].copy_from_slice(&0u32.to_le_bytes());
        buf[wave_tbl + 8..wave_tbl + 12].copy_from_slice(&(wave_size as u32).to_le_bytes());
        buf[wave_tbl + 12..wave_tbl + 16].copy_from_slice(&1u32.to_le_bytes());

        // Cue entry 0
        put_ptr(&mut buf, cue_tbl, str_cue_off);
        put_ptr(&mut buf, cue_tbl + 4, wave_tbl + 4);

        // Sound entry 0
        put_ptr(&mut buf, sound_tbl, str_snd_off);
        buf[sound_tbl + 4..sound_tbl + 8].copy_from_slice(&1u32.to_le_bytes());
        put_ptr(&mut buf, sound_tbl + 16, cue_list_off);
        put_ptr(&mut buf, cue_list_off, cue_tbl);

        buf[str_cue_off..str_cue_off + cue_name.len()].copy_from_slice(cue_name);
        buf[str_snd_off..str_snd_off + snd_name.len()].copy_from_slice(snd_name);

        // Wave header + PCM
        buf[wave_data_off..wave_data_off + 2].copy_from_slice(&1u16.to_le_bytes());
        buf[wave_data_off + 2..wave_data_off + 4].copy_from_slice(&1u16.to_le_bytes());
        buf[wave_data_off + 4..wave_data_off + 8].copy_from_slice(&22050u32.to_le_bytes());
        buf[wave_data_off + 8..wave_data_off + 12].copy_from_slice(&44100u32.to_le_bytes());
        buf[wave_data_off + 12..wave_data_off + 14].copy_from_slice(&2u16.to_le_bytes());
        buf[wave_data_off + 14..wave_data_off + 16].copy_from_slice(&16u16.to_le_bytes());
        for (i, &s) in pcm.iter().enumerate() {
            let off = wave_data_off + WAVE_FORMAT_HEADER_LEN + i * 2;
            buf[off..off + 2].copy_from_slice(&s.to_le_bytes());
        }
        buf
    }

    #[test]
    fn parses_synthetic_dba_and_writes_wav() {
        let data = build_synthetic_dba();
        let bank = DbaBank::parse(&data).expect("parse synthetic dba");
        assert_eq!(bank.waves.len(), 1);
        assert!(bank.waves[0].looping);
        assert_eq!(bank.cues[0].name, "beep_cue");
        assert_eq!(bank.sounds[0].name, "beep");
        let (wave, samples) = bank.decode_sound_pcm(&data, "BEEP").expect("decode pcm");
        assert_eq!(wave.sample_rate, 22050);
        assert_eq!(samples, vec![100, -200, 300, -400]);

        let wav = write_wav(&samples, wave.sample_rate, wave.channels);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 8);
    }

    #[test]
    fn rejects_truncated_or_bad_magic() {
        assert!(matches!(
            DbaBank::parse(&[0u8; 10]),
            Err(SoundError::TooShort)
        ));
        let bad = vec![0u8; 0x60 + DOMS_HEADER_LEN];
        assert!(matches!(DbaBank::parse(&bad), Err(SoundError::TooShort)));
    }

    #[test]
    fn parses_synthetic_emitters_and_zones() {
        let mut em = vec![0u8; 8 + 128];
        em[0..2].copy_from_slice(&1u16.to_le_bytes());
        em[2..4].copy_from_slice(&2u16.to_le_bytes());
        em[4..8].copy_from_slice(&128u32.to_le_bytes());
        em[8 + 4..8 + 13].copy_from_slice(b"air_loop\0");
        em[8 + 0x2c..8 + 0x30].copy_from_slice(&1.5f32.to_bits().to_le_bytes());
        em[8 + 0x30..8 + 0x34].copy_from_slice(&2.5f32.to_bits().to_le_bytes());
        em[8 + 0x34..8 + 0x38].copy_from_slice(&3.5f32.to_bits().to_le_bytes());
        em[8 + 0x38..8 + 0x3c].copy_from_slice(&15.0f32.to_bits().to_le_bytes());
        em[8 + 0x44..8 + 0x48].copy_from_slice(&0.5f32.to_bits().to_le_bytes());
        let parsed = parse_emitters_chunk(&em).expect("parse emitters");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].sound_name, "air_loop");
        assert_eq!(parsed[0].position, [1.5, 2.5, 3.5]);
        assert!((parsed[0].radius - 15.0).abs() < 1e-6);

        let mut zn = vec![0u8; 8 + 192];
        zn[0..2].copy_from_slice(&1u16.to_le_bytes());
        zn[2..4].copy_from_slice(&2u16.to_le_bytes());
        zn[4..8].copy_from_slice(&192u32.to_le_bytes());
        zn[8 + 0x48..8 + 0x50].copy_from_slice(b"HANGAR\0\0");
        let zones = parse_sound_zones_chunk(&zn).expect("parse zones");
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].name, "HANGAR");
    }
}
