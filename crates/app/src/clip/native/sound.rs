//! The little interface sounds: synthesized at first use into WAVs in memory, played with
//! `PlaySoundW`. ported from Tinycast EdgeDrop (owner's own project): `sound.go`.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug)]
#[expect(dead_code, reason = "the panel plays the ones this part does not")]
pub(crate) enum Sfx {
    DialTick,
    ToggleOn,
    ToggleOff,
    ButtonClick,
    Delete,
    ExpandOpen,
    ExpandClose,
    CardOpen,
    CardClose,
}

static ON: AtomicBool = AtomicBool::new(true);

pub(crate) fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// One oscillator: frequency slides from `f0` to `f1`, volume fades from `gain` to nothing.
struct Voice {
    triangle: bool,
    f0: f64,
    f1: f64,
    seconds: f64,
    gain: f64,
}

const fn sine(f0: f64, f1: f64, seconds: f64, gain: f64) -> Voice {
    Voice { triangle: false, f0, f1, seconds, gain }
}

const fn triangle(f0: f64, f1: f64, seconds: f64, gain: f64) -> Voice {
    Voice { triangle: true, f0, f1, seconds, gain }
}

const RATE: f64 = 44100.0;

/// A mono 16-bit WAV of the voices mixed.
fn synth(voices: &[Voice]) -> Vec<u8> {
    let longest = voices.iter().fold(0.0_f64, |m, v| m.max(v.seconds));
    let n = ((longest + 0.004) * RATE) as usize;
    let mut samples = vec![0.0_f64; n];
    for v in voices {
        let mut phase = 0.0_f64;
        let length = ((v.seconds * RATE) as usize).min(n);
        for (i, sample) in samples.iter_mut().take(length).enumerate() {
            let k = i as f64 / RATE / v.seconds;
            // Exponential ramps, like Web Audio's.
            let f = v.f0 * (v.f1 / v.f0).powf(k);
            let g = v.gain * (0.001 / v.gain).powf(k);
            phase += std::f64::consts::TAU * f / RATE;
            *sample += if v.triangle {
                let p = (phase / std::f64::consts::TAU).fract();
                (4.0 * (p - 0.5).abs() - 1.0) * g
            } else {
                phase.sin() * g
            };
        }
    }
    let data = (n * 2) as u32;
    let mut wav = Vec::with_capacity(44 + n * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
    wav.extend_from_slice(&(RATE as u32).to_le_bytes());
    wav.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    wav
}

/// In [`Sfx`]'s order. Lives as long as the process, so an asynchronous play can keep reading.
static BANK: LazyLock<[Vec<u8>; 9]> = LazyLock::new(|| {
    [
        synth(&[sine(2600., 700., 0.010, 0.18), triangle(180., 60., 0.012, 0.08)]),
        synth(&[sine(2200., 950., 0.014, 0.15), triangle(220., 70., 0.016, 0.10)]),
        synth(&[sine(1300., 450., 0.014, 0.11), triangle(150., 40., 0.016, 0.10)]),
        synth(&[sine(2100., 900., 0.009, 0.10)]),
        synth(&[sine(1400., 250., 0.014, 0.14), triangle(150., 40., 0.016, 0.12)]),
        synth(&[sine(450., 1250., 0.022, 0.12), triangle(90., 180., 0.026, 0.09)]),
        synth(&[sine(1100., 380., 0.018, 0.12), triangle(140., 60., 0.022, 0.09)]),
        synth(&[sine(650., 1650., 0.028, 0.15), triangle(975., 2475., 0.0224, 0.06)]),
        synth(&[sine(1500., 480., 0.022, 0.15), triangle(2250., 720., 0.0176, 0.06)]),
    ]
});

pub(crate) fn play(sfx: Sfx) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    #[cfg(windows)]
    {
        use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
        use windows::core::PCWSTR;
        let wav = &BANK[sfx as usize];
        // SAFETY: with SND_MEMORY the pointer is a whole WAV file; it is never freed.
        let _ = unsafe {
            PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT)
        };
    }
    #[cfg(not(windows))]
    let _ = (sfx, &BANK);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_a_whole_wav() {
        for wav in BANK.iter() {
            assert_eq!(&wav[..4], b"RIFF");
            let data = u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize;
            assert_eq!(wav.len(), 44 + data);
            assert!(data > 0);
        }
    }
}
