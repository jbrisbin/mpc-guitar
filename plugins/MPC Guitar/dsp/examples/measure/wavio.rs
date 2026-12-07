//! 16-bit listening files. Levels in the report are measured before this scale.

use std::fs::File;
use std::io::Write;
use std::path::Path;

/// Writes a mono 16-bit WAV, scaled so the file peaks at about −1 dBFS.
/// Returns the gain applied (1 when the take was already quiet).
pub fn write_listen(path: &Path, sr: u32, audio: &[f32]) -> f32 {
    let peak = audio.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
    let gain = if peak > 1e-8 { 0.89 / peak } else { 1.0 };
    let mut file =
        File::create(path).unwrap_or_else(|err| panic!("create {}: {err}", path.display()));
    let data_bytes = audio.len() * 2;
    let riff_size = 36 + data_bytes;
    file.write_all(b"RIFF").unwrap();
    file.write_all(&(riff_size as u32).to_le_bytes()).unwrap();
    file.write_all(b"WAVEfmt ").unwrap();
    file.write_all(&16u32.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap();
    file.write_all(&sr.to_le_bytes()).unwrap();
    file.write_all(&(sr * 2).to_le_bytes()).unwrap();
    file.write_all(&2u16.to_le_bytes()).unwrap();
    file.write_all(&16u16.to_le_bytes()).unwrap();
    file.write_all(b"data").unwrap();
    file.write_all(&(data_bytes as u32).to_le_bytes()).unwrap();
    for sample in audio {
        let scaled = (f32::from(*sample) * gain).clamp(-1.0, 1.0);
        let pcm = (scaled * 32767.0).round() as i16;
        file.write_all(&pcm.to_le_bytes()).unwrap();
    }
    gain
}

pub fn write_csv(path: &Path, header: &str, rows: impl IntoIterator<Item = (f64, f64)>) {
    let mut file =
        File::create(path).unwrap_or_else(|err| panic!("create {}: {err}", path.display()));
    writeln!(file, "{header}").unwrap();
    for (x, y) in rows {
        writeln!(file, "{x:.8},{y:.8}").unwrap();
    }
}
