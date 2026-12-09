//! Âm thanh nước đi — port `desktop/sounds.py`: synth WAV PCM 16-bit (22050 Hz),
//! phát qua `PlaySoundW` (winmm.dll) bằng FFI trực tiếp, không cần thêm crate.

use crate::game::move_squares;
use shakmaty::{Chess, Move, Position};

fn synth_wav(tones: &[(f64, f64, f64)]) -> Vec<u8> {
    const RATE: u32 = 22050;
    let mut frames: Vec<i16> = Vec::new();
    for (freq, dur, gain) in tones {
        let count = ((RATE as f64 * dur) as usize).max(1);
        for i in 0..count {
            let t = i as f64 / RATE as f64;
            let env = (-t * (18.0 / dur.max(0.03))).exp();
            let sample = 0.78 * (2.0 * std::f64::consts::PI * freq * t).sin()
                + 0.22 * (4.0 * std::f64::consts::PI * freq * t).sin();
            let v = (32767.0 * gain * env * sample).round().clamp(-32767.0, 32767.0) as i16;
            frames.push(v);
        }
    }
    let data_len = (frames.len() * 2) as u32;
    let mut out: Vec<u8> = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in &frames {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn sounds() -> std::collections::HashMap<&'static str, Vec<u8>> {
    use std::collections::HashMap;
    let mut m: HashMap<&'static str, Vec<u8>> = HashMap::new();
    m.insert("move", synth_wav(&[(210.0, 0.055, 0.35)]));
    m.insert("capture", synth_wav(&[(320.0, 0.045, 0.48), (150.0, 0.055, 0.32)]));
    m.insert("castle", synth_wav(&[(220.0, 0.045, 0.34), (260.0, 0.055, 0.34)]));
    m.insert("check", synth_wav(&[(520.0, 0.075, 0.42), (660.0, 0.09, 0.38)]));
    m.insert("game_end", synth_wav(&[(440.0, 0.09, 0.35), (554.37, 0.09, 0.35), (659.25, 0.16, 0.38)]));
    m
}

/// Port `classify_move_sound`.
pub fn classify_move_sound(_board_before: &Chess, mv: &Move, board_after: &Chess) -> &'static str {
    let _ = move_squares(mv);
    if board_after.is_checkmate() || board_after.is_stalemate() {
        "game_end"
    } else if board_after.is_check() {
        "check"
    } else if mv.is_castle() {
        "castle"
    } else if mv.is_capture() {
        "capture"
    } else {
        "move"
    }
}

#[cfg(windows)]
mod ffi {
    use std::ffi::c_void;
    #[link(name = "winmm")]
    extern "system" {
        pub fn PlaySoundW(psz_sound: *const u16, hmod: *const c_void, fdw_sound: u32) -> i32;
    }
    pub const SND_MEMORY: u32 = 0x0004;
    pub const SND_ASYNC: u32 = 0x0001;
    pub const SND_NODEFAULT: u32 = 0x0002;
}

pub fn play_sound(kind: &str) {
    let map = sounds();
    let Some(data) = map.get(kind) else { return };
    play_wav_bytes(data);
}

#[cfg(windows)]
fn play_wav_bytes(data: &[u8]) {
    // PlaySoundW với SND_MEMORY tham chiếu bộ nhớ trong lúc phát bất đồng bộ:**
    // giữ buffer sống bằng cách leak một bản sao nhỏ (vài KB, phát không thường xuyên).
    let leaked: &'static [u8] = Box::leak(data.to_vec().into_boxed_slice());
    let ptr = leaked.as_ptr();
    unsafe {
        ffi::PlaySoundW(
            ptr as *const u16,
            std::ptr::null(),
            ffi::SND_MEMORY | ffi::SND_ASYNC | ffi::SND_NODEFAULT,
        );
    }
}

#[cfg(not(windows))]
fn play_wav_bytes(_data: &[u8]) {
    // Nền tảng khác: bỏ qua (app hướng Windows như bản gốc).
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{move_from_uci, parse_fen};

    #[test]
    fn classify_and_wav_header() {
        let b = parse_fen(crate::game::STARTING_FEN).unwrap();
        let mv = move_from_uci(&b, "e2e4").unwrap();
        let after = b.clone().play(&mv).unwrap();
        assert_eq!(classify_move_sound(&b, &mv, &after), "move");
        let wav = synth_wav(&[(440.0, 0.05, 0.3)]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert!(wav.len() > 44);
    }
}
