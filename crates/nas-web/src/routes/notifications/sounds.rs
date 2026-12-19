//! Generación en memoria de tonos WAV tipo Windows XP para notificaciones del navegador.

use std::sync::OnceLock;

use axum::{
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::AppState;

struct XpNote {
    start: f64,
    dur: f64,
    freqs: &'static [f64],
    attack: f64,
    decay: f64,
    wood: f64,
}

fn synth_xp_wav(notes: &[XpNote], duration: f64, gain: f64) -> Vec<u8> {
    let sr = 22_050usize;
    let total = (sr as f64 * duration) as usize;
    let mut mix = vec![0.0_f64; total];
    for note in notes {
        let si = (note.start * sr as f64) as usize;
        let li = (note.dur * sr as f64) as usize;
        let nf = note.freqs.len().max(1) as f64;
        for i in 0..li {
            let idx = si + i;
            if idx >= total {
                break;
            }
            let t = i as f64 / sr as f64;
            let att = if t < note.attack {
                t / note.attack
            } else {
                1.0
            };
            let env = att * (-t * note.decay).exp();
            let mut s = 0.0_f64;
            for &f in note.freqs {
                let w = 2.0 * std::f64::consts::PI * f * t;
                s += w.sin() + note.wood * (2.0 * w).sin() + (note.wood * 0.45) * (3.0 * w).sin();
            }
            mix[idx] += (s / nf) * env * gain;
        }
    }
    let delay = (sr as f64 * 0.048) as usize;
    for i in delay..total {
        mix[i] += mix[i - delay] * 0.18;
    }
    let data_len = (total * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&(sr as u32).to_le_bytes());
    out.extend_from_slice(&((sr * 2) as u32).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for v in mix {
        let sample = (v.tanh().clamp(-0.98, 0.98) * 32767.0).round() as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Genera y almacena en caché un archivo WAV PCM 16-bit estilo Windows XP según severidad.
pub(super) fn xp_wav_bytes(kind: &str) -> &'static [u8] {
    static INFO_WAV: OnceLock<Vec<u8>> = OnceLock::new();
    static WARN_WAV: OnceLock<Vec<u8>> = OnceLock::new();
    static DANGER_WAV: OnceLock<Vec<u8>> = OnceLock::new();

    match kind {
        "danger" => DANGER_WAV.get_or_init(|| {
            synth_xp_wav(
                &[
                    XpNote {
                        start: 0.00,
                        dur: 0.17,
                        freqs: &[174.61, 261.63, 415.30],
                        attack: 0.004,
                        decay: 10.0,
                        wood: 0.38,
                    },
                    XpNote {
                        start: 0.12,
                        dur: 0.44,
                        freqs: &[155.56, 233.08, 392.00],
                        attack: 0.004,
                        decay: 6.2,
                        wood: 0.36,
                    },
                ],
                0.58,
                0.68,
            )
        }),
        "warning" => WARN_WAV.get_or_init(|| {
            synth_xp_wav(
                &[
                    XpNote {
                        start: 0.00,
                        dur: 0.20,
                        freqs: &[440.0, 554.37, 659.25],
                        attack: 0.006,
                        decay: 8.0,
                        wood: 0.26,
                    },
                    XpNote {
                        start: 0.14,
                        dur: 0.50,
                        freqs: &[587.33, 739.99, 880.0],
                        attack: 0.006,
                        decay: 4.8,
                        wood: 0.24,
                    },
                ],
                0.66,
                0.62,
            )
        }),
        _ => INFO_WAV.get_or_init(|| {
            synth_xp_wav(
                &[
                    XpNote {
                        start: 0.00,
                        dur: 0.24,
                        freqs: &[659.25, 987.77],
                        attack: 0.008,
                        decay: 7.5,
                        wood: 0.22,
                    },
                    XpNote {
                        start: 0.11,
                        dur: 0.48,
                        freqs: &[830.61, 987.77, 1318.51],
                        attack: 0.008,
                        decay: 5.0,
                        wood: 0.18,
                    },
                ],
                0.62,
                0.58,
            )
        }),
    }
}

fn wav_response(kind: &str) -> Response {
    let bytes = xp_wav_bytes(kind);
    let mut res = (StatusCode::OK, bytes).into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/wav"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    res
}

/// Sirve el tono WAV offline estilo XP para avisos informativos.
pub async fn sound_xp_info() -> Response {
    wav_response("info")
}

/// Sirve el tono WAV offline estilo XP para advertencias.
pub async fn sound_xp_warning() -> Response {
    wav_response("warning")
}

/// Sirve el tono WAV offline estilo XP para errores críticos.
pub async fn sound_xp_danger() -> Response {
    wav_response("danger")
}

/// Router público de sonidos WAV estáticos de notificación (mismo origen `'self'`).
pub fn sounds_router() -> Router<AppState> {
    Router::new()
        .route("/sounds/xp-info.wav", get(sound_xp_info))
        .route("/sounds/xp-warning.wav", get(sound_xp_warning))
        .route("/sounds/xp-danger.wav", get(sound_xp_danger))
}
