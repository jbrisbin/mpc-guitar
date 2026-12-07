//! Test signals. The Karplus-Strong pluck is a repeatable stand-in for a DI
//! recording; pass `--di` to render a real one as well.

use std::f64::consts::PI;
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub struct Lcg(u64);

impl Lcg {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

pub fn sine(sr: f32, freq: f32, seconds: f64, amplitude: f32) -> Vec<f32> {
    let n = (f64::from(sr) * seconds) as usize;
    (0..n)
        .map(|i| amplitude * (2.0 * PI * f64::from(freq) * i as f64 / f64::from(sr)).sin() as f32)
        .collect()
}

/// Frequency of FFT bin `bin` in a window of `n` samples, and that exact Hz.
pub fn coherent(sr: f32, n: usize, target_hz: f32) -> (f32, usize) {
    let bin = ((f64::from(target_hz) * n as f64 / f64::from(sr)).round() as usize).max(1);
    let bin = bin.min(n / 2 - 1);
    let freq = bin as f32 * sr / n as f32;
    (freq, bin)
}

pub fn coherent_sine(sr: f32, n: usize, bin: usize, amplitude: f32) -> Vec<f32> {
    let freq = bin as f32 * sr / n as f32;
    (0..n)
        .map(|i| amplitude * (2.0 * PI * f64::from(freq) * i as f64 / f64::from(sr)).sin() as f32)
        .collect()
}

/// Asymmetric high-band tone: fundamental plus a phase-locked second harmonic.
pub fn skewed_tone(sr: f32, freq: f32, seconds: f64) -> Vec<f32> {
    let n = (f64::from(sr) * seconds) as usize;
    (0..n)
        .map(|i| {
            let w = 2.0 * PI * f64::from(freq) * i as f64 / f64::from(sr);
            (0.30 * w.sin() + 0.12 * (2.0 * w).sin()) as f32
        })
        .collect()
}

pub fn impulse(n: usize, amplitude: f32) -> Vec<f32> {
    let mut x = vec![0.0; n];
    if n > 0 {
        x[0] = amplitude;
    }
    x
}

pub fn dc(n: usize, amplitude: f32) -> Vec<f32> {
    vec![amplitude; n]
}

/// Noise-excited string. `decay` near 1 rings; 0.996 is a short electric note.
pub fn pluck(sr: f32, freq: f32, seconds: f64, decay: f32, seed: u64) -> Vec<f32> {
    let n = (f64::from(sr) * seconds) as usize;
    let period = (f64::from(sr) / f64::from(freq)).round().max(2.0) as usize;
    let mut rng = Lcg::new(seed);
    let mut buf: Vec<f32> = (0..period).map(|_| rng.next()).collect();
    // One averaging pass takes the edge off the initial click.
    for i in 0..period {
        buf[i] = 0.5 * (buf[i] + buf[(i + 1) % period]);
    }
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    for _ in 0..n {
        let x = buf[i];
        let avg = 0.5 * (buf[i] + buf[(i + 1) % period]);
        buf[i] = avg * decay;
        out.push(x);
        i = (i + 1) % period;
    }
    // A short pick transient, slightly one-sided, so drive DC is exercised.
    let pick = (0.002 * f64::from(sr)) as usize;
    for (n, sample) in out.iter_mut().enumerate().take(pick) {
        let env = 1.0 - n as f32 / pick as f32;
        *sample += 0.35 * env;
    }
    normalise_peak(&mut out, 0.4);
    out
}

pub fn chord(sr: f32, seconds: f64) -> Vec<f32> {
    let a = pluck(sr, 196.0, seconds, 0.996, 11);
    let b = pluck(sr, 247.0, seconds, 0.995, 29);
    let c = pluck(sr, 294.0, seconds, 0.994, 47);
    let mut out: Vec<f32> = a
        .iter()
        .zip(b.iter())
        .zip(c.iter())
        .map(|((a, b), c)| a + 0.8 * b + 0.7 * c)
        .collect();
    normalise_peak(&mut out, 0.45);
    out
}

pub fn noise(n: usize, amplitude: f32, seed: u64) -> Vec<f32> {
    let mut rng = Lcg::new(seed);
    (0..n).map(|_| rng.next() * amplitude).collect()
}

/// Decaying noise used as a stand-in cabinet when measuring convolver cost.
pub fn synthetic_cab(n: usize, sr: f32, seed: u64) -> Vec<f32> {
    let mut rng = Lcg::new(seed);
    (0..n)
        .map(|i| {
            let t = i as f32 / sr;
            rng.next() * (-t * 12.0).exp()
        })
        .collect()
}

pub fn normalise_peak(x: &mut [f32], peak: f32) {
    let max = x.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
    if max > 0.0 {
        let g = peak / max;
        for s in x {
            *s *= g;
        }
    }
}

pub fn concat(parts: &[Vec<f32>], gap: usize) -> Vec<f32> {
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.extend(std::iter::repeat_n(0.0, gap));
        }
        out.extend_from_slice(part);
    }
    out
}

/// Plugin rule: the first 1 second at the file's own rate is kept.
pub fn truncate_like_plugin(samples: &[f32], rate: f32) -> Vec<f32> {
    let cap = (1.0 * f64::from(rate)).ceil() as usize;
    samples[..cap.min(samples.len())].to_vec()
}

pub struct WavFile {
    pub rate: f32,
    pub channels: Vec<Vec<f32>>,
}

pub fn read_wav(path: &Path) -> Result<WavFile, String> {
    let mut file = File::open(path).map_err(|err| format!("open {}: {err}", path.display()))?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)
        .map_err(|err| format!("read {}: {err}", path.display()))?;
    parse_wav(&data).map_err(|err| format!("{}: {err}", path.display()))
}

fn parse_wav(data: &[u8]) -> Result<WavFile, String> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("not a RIFF WAVE file".into());
    }
    let mut offset = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut rate = 0u32;
    let mut bits = 0u16;
    let mut block = 0u16;
    let mut pcm = None;
    while offset + 8 <= data.len() {
        let id = &data[offset..offset + 4];
        let size = u32::from_le_bytes(data[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let start = offset + 8;
        let end = start.saturating_add(size).min(data.len());
        if id == b"fmt " && end - start >= 16 {
            audio_format = u16::from_le_bytes(data[start..start + 2].try_into().unwrap());
            channels = u16::from_le_bytes(data[start + 2..start + 4].try_into().unwrap());
            rate = u32::from_le_bytes(data[start + 4..start + 8].try_into().unwrap());
            block = u16::from_le_bytes(data[start + 12..start + 14].try_into().unwrap());
            bits = u16::from_le_bytes(data[start + 14..start + 16].try_into().unwrap());
        } else if id == b"data" {
            pcm = Some(&data[start..end]);
        }
        offset = start + size + (size & 1);
    }
    let pcm = pcm.ok_or("WAVE file has no data chunk")?;
    if channels == 0 || rate == 0 || block == 0 {
        return Err("incomplete fmt chunk".into());
    }
    let frames = pcm.len() / block as usize;
    let mut out = vec![Vec::with_capacity(frames); channels as usize];
    for frame in 0..frames {
        for ch in 0..channels as usize {
            let at = frame * block as usize + ch * (bits as usize / 8);
            let sample = decode_sample(audio_format, bits, &pcm[at..])?;
            out[ch].push(sample);
        }
    }
    Ok(WavFile {
        rate: rate as f32,
        channels: out,
    })
}

fn decode_sample(format: u16, bits: u16, bytes: &[u8]) -> Result<f32, String> {
    // 1 = integer PCM, 3 = IEEE float. 8-bit PCM is unsigned.
    match (format, bits) {
        (1, 8) => Ok((bytes[0] as f32 - 128.0) / 128.0),
        (1, 16) => {
            let v = i16::from_le_bytes(bytes[..2].try_into().unwrap());
            Ok(v as f32 / 32768.0)
        }
        (1, 24) => {
            let mut v = (bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i32) << 16);
            if v & 0x0080_0000 != 0 {
                v |= !0x00FF_FFFF;
            }
            Ok(v as f32 / 8_388_608.0)
        }
        (1, 32) => {
            let v = i32::from_le_bytes(bytes[..4].try_into().unwrap());
            Ok(v as f32 / 2_147_483_648.0)
        }
        (3, 32) => Ok(f32::from_le_bytes(bytes[..4].try_into().unwrap())),
        _ => Err(format!("unsupported WAV format {format} / {bits}-bit")),
    }
}

pub fn mono(wav: &WavFile) -> Vec<f32> {
    let frames = wav.channels.first().map(Vec::len).unwrap_or(0);
    let scale = wav.channels.len().max(1) as f32;
    (0..frames)
        .map(|i| wav.channels.iter().map(|ch| ch[i]).sum::<f32>() / scale)
        .collect()
}

/// Display name, matching the plugin's "01 - Name.wav" rule closely enough
/// for report labels.
pub fn display_name(file_name: &str) -> String {
    let stem = file_name.trim_end_matches(".wav").trim_end_matches(".WAV");
    let mut chars = stem.chars().peekable();
    let mut skipped = false;
    while matches!(chars.peek(), Some(c) if c.is_ascii_digit()) {
        chars.next();
        skipped = true;
    }
    if skipped {
        while matches!(chars.peek(), Some(' ')) {
            chars.next();
        }
        if matches!(chars.peek(), Some('-' | '_' | '.')) {
            chars.next();
            while matches!(chars.peek(), Some(' ')) {
                chars.next();
            }
        }
    }
    let name: String = chars.collect();
    if name.is_empty() {
        stem.to_string()
    } else {
        name
    }
}
