//! Metrics for renders. The FFT and the sine analysis are checked by
//! [`self_check`] before any plugin measurement is trusted.

use std::f64::consts::PI;

pub fn db20(amplitude: f64) -> f64 {
    if amplitude <= 1e-20 {
        -400.0
    } else {
        20.0 * amplitude.log10()
    }
}

pub fn db10(power: f64) -> f64 {
    if power <= 1e-30 {
        -400.0
    } else {
        10.0 * power.log10()
    }
}

pub fn peak(x: &[f32]) -> f32 {
    x.iter().map(|v| v.abs()).fold(0.0, f32::max)
}

pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    let power = x.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>() / x.len() as f64;
    power.sqrt()
}

pub fn mean(x: &[f32]) -> f64 {
    if x.is_empty() {
        0.0
    } else {
        x.iter().map(|v| f64::from(*v)).sum::<f64>() / x.len() as f64
    }
}

pub fn max_abs_diff(x: &[f32]) -> f32 {
    x.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max)
}

pub fn finite(x: &[f32]) -> bool {
    x.iter().all(|v| v.is_finite())
}

/// In-place radix-2 DFT. `re`/`im` length must be a power of two.
pub fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f64;
        let (wlen_re, wlen_im) = (ang.cos(), ang.sin());
        let mut start = 0;
        while start < n {
            let (mut wr, mut wi) = (1.0, 0.0);
            for k in 0..len / 2 {
                let ur = re[start + k];
                let ui = im[start + k];
                let vr = re[start + k + len / 2] * wr - im[start + k + len / 2] * wi;
                let vi = re[start + k + len / 2] * wi + im[start + k + len / 2] * wr;
                re[start + k] = ur + vr;
                im[start + k] = ui + vi;
                re[start + k + len / 2] = ur - vr;
                im[start + k + len / 2] = ui - vi;
                let next = wr * wlen_re - wi * wlen_im;
                wi = wr * wlen_im + wi * wlen_re;
                wr = next;
            }
            start += len;
        }
        len *= 2;
    }
}

fn amplitude_at(re: &[f64], im: &[f64], bin: usize) -> f64 {
    let n = re.len();
    if bin == 0 || bin == n / 2 {
        re[bin].abs() / n as f64
    } else {
        2.0 * re[bin].hypot(im[bin]) / n as f64
    }
}

pub fn alias_hz(freq: f64, sr: f64) -> f64 {
    let mut f = freq.rem_euclid(sr);
    if f > sr * 0.5 {
        f = sr - f;
    }
    f
}

#[allow(dead_code)]
pub struct Distortion {
    pub fundamental_hz: f64,
    pub fundamental_db: f64,
    pub thd: f64,
    pub thdn: f64,
    pub dc_db: f64,
    /// Strongest bin that is not DC and not a folded harmonic, relative to the fundamental.
    pub alias_hz: f64,
    pub alias_rel_db: f64,
    pub spectrum_db: Vec<f64>,
}

/// Rectangular-window analysis of a coherent sine. `fund_bin` is the bin of the
/// fundamental in a power-of-two buffer (`freq = bin * sr / len`).
pub fn analyze_sine(x: &[f32], sr: f32, fund_bin: usize) -> Distortion {
    assert!(x.len().is_power_of_two(), "analysis window must be 2^n");
    let n = x.len();
    let mut re = vec![0.0; n];
    let mut im = vec![0.0; n];
    for (i, &sample) in x.iter().enumerate() {
        re[i] = f64::from(sample);
    }
    fft(&mut re, &mut im);
    let amp = |bin: usize| amplitude_at(&re, &im, bin);
    let a1 = amp(fund_bin);
    let f0 = fund_bin as f64 * f64::from(sr) / n as f64;
    let mut used = vec![fund_bin];
    let mut harm_pow = 0.0;
    for h in 2..25 {
        let folded = alias_hz(h as f64 * f0, f64::from(sr));
        let exact = folded * n as f64 / f64::from(sr);
        let bin = exact.round() as usize;
        if bin == 0 || bin >= n / 2 || (exact - bin as f64).abs() > 0.05 || used.contains(&bin) {
            continue;
        }
        used.push(bin);
        let a = amp(bin);
        harm_pow += a * a;
    }
    let mut rest = 0.0;
    let mut alias_a = 0.0;
    let mut alias_bin = 0usize;
    for bin in 1..n / 2 {
        if used.contains(&bin) {
            continue;
        }
        let a = amp(bin);
        rest += a * a;
        if a > alias_a {
            alias_a = a;
            alias_bin = bin;
        }
    }
    let thd = if a1 > 0.0 { harm_pow.sqrt() / a1 } else { 0.0 };
    let thdn = if a1 > 0.0 {
        (harm_pow + rest).sqrt() / a1
    } else {
        0.0
    };
    let spectrum_db = (0..n / 2).map(|bin| db20(amp(bin))).collect();
    Distortion {
        fundamental_hz: f0,
        fundamental_db: db20(a1),
        thd,
        thdn,
        dc_db: db20(amp(0)),
        alias_hz: alias_bin as f64 * f64::from(sr) / n as f64,
        alias_rel_db: db20(alias_a) - db20(a1.max(1e-20)),
        spectrum_db,
    }
}

/// Complex DTFT at one frequency, sum y[n] e^{-jwn}. Magnitude is |H| when
/// `x` is an impulse response. A direct sum keeps the phase (group delay)
/// honest; a Goertzel magnitude recurrence does not.
pub fn dft_at(x: &[f32], sr: f64, hz: f64) -> (f64, f64) {
    let w = 2.0 * PI * hz / sr;
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &sample) in x.iter().enumerate() {
        let angle = w * n as f64;
        let value = f64::from(sample);
        re += value * angle.cos();
        im -= value * angle.sin();
    }
    (re.hypot(im), im.atan2(re))
}

/// Mean |H|^2 from 80 Hz to 8 kHz, equal weight per octave. Same grid as the
/// cabinet normaliser, so a ratio of two impulse responses cancels Tone.
pub fn band_power(x: &[f32], sr: f64) -> f64 {
    const LOW: f64 = 80.0;
    const HIGH: f64 = 8_000.0;
    const POINTS: usize = 48;
    let high = HIGH.min(0.45 * sr);
    let mut total = 0.0;
    for i in 0..POINTS {
        let t = i as f64 / (POINTS - 1) as f64;
        let hz = LOW * (high / LOW).powf(t);
        let (mag, _) = dft_at(x, sr, hz);
        total += mag * mag;
    }
    total / POINTS as f64
}

pub fn onset(x: &[f32], relative_db: f64) -> Option<usize> {
    let peak = peak(x);
    if peak == 0.0 {
        return None;
    }
    let threshold = peak * 10f32.powf((relative_db as f32) / 20.0);
    x.iter().position(|sample| sample.abs() >= threshold)
}

/// Peak sample-to-sample step near grain boundaries, divided by the 95th
/// percentile step away from those boundaries. A smooth window stays near 1.
pub fn boundary_step_ratio(x: &[f32], period: usize) -> f64 {
    if period < 8 || x.len() < period {
        return 0.0;
    }
    let half = period / 2;
    let diffs: Vec<f32> = x.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let mut near = 0.0f32;
    let mut far = Vec::new();
    for (i, diff) in diffs.iter().enumerate() {
        let pos = (i + 1) % half;
        let dist = pos.min(half - pos);
        if dist <= 2 {
            near = near.max(*diff);
        } else {
            far.push(*diff);
        }
    }
    if far.is_empty() {
        return 0.0;
    }
    far.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let index = ((far.len() - 1) as f64 * 0.95) as usize;
    let reference = f64::from(far[index]);
    if reference <= 1e-12 {
        0.0
    } else {
        f64::from(near) / reference
    }
}

/// Amplitude of a probe sine inside successive windows.
pub fn probe_amplitude(x: &[f32], sr: f32, freq: f32, win: usize, hop: usize) -> Vec<(usize, f64)> {
    if win == 0 || hop == 0 || x.len() < win {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i + win <= x.len() {
        let mut re = 0.0;
        let mut im = 0.0;
        for n in 0..win {
            let angle = 2.0 * PI * f64::from(freq) * (i + n) as f64 / f64::from(sr);
            let sample = f64::from(x[i + n]);
            re += sample * angle.cos();
            im -= sample * angle.sin();
        }
        out.push((i + win / 2, 2.0 * re.hypot(im) / win as f64));
        i += hop;
    }
    out
}

/// First time the curve reaches `fraction` of the way from `start_level` to `end_level`.
pub fn crossing_ms(
    curve: &[(usize, f64)],
    sr: f32,
    origin: usize,
    start_level: f64,
    end_level: f64,
    fraction: f64,
) -> Option<f64> {
    let target = start_level + (end_level - start_level) * fraction;
    let rising = end_level >= start_level;
    for &(sample, value) in curve {
        if sample < origin {
            continue;
        }
        let hit = if rising {
            value >= target
        } else {
            value <= target
        };
        if hit {
            return Some((sample - origin) as f64 / f64::from(sr) * 1_000.0);
        }
    }
    None
}

pub fn self_check() {
    let sr = 48_000.0f32;
    let n = 8192usize;
    let bin = 170usize;
    let freq = bin as f32 * sr / n as f32;
    let mut pure = vec![0.0f32; n];
    let mut dirty = vec![0.0f32; n];
    for i in 0..n {
        let w = 2.0 * PI * f64::from(freq) * i as f64 / f64::from(sr);
        pure[i] = w.sin() as f32;
        dirty[i] = pure[i] + 0.1 * (3.0 * w).sin() as f32;
    }
    let clean = analyze_sine(&pure, sr, bin);
    assert!(
        clean.thd < 1e-5 && (clean.fundamental_db).abs() < 0.01,
        "pure sine THD {} fundamental {} dB",
        clean.thd,
        clean.fundamental_db
    );
    let dist = analyze_sine(&dirty, sr, bin);
    assert!(
        (dist.thd - 0.1).abs() < 1e-3,
        "expected THD 0.1, got {}",
        dist.thd
    );
    let impulse = {
        let mut x = vec![0.0f32; 4096];
        x[0] = 1.0;
        x
    };
    let (mag, _) = dft_at(&impulse, f64::from(sr), 1_000.0);
    assert!((mag - 1.0).abs() < 1e-6, "impulse magnitude {mag}");
    let mut delayed = vec![0.0f32; 4096];
    delayed[40] = 1.0;
    let (_, p1) = dft_at(&delayed, 48_000.0, 1_000.0);
    let (_, p2) = dft_at(&delayed, 48_000.0, 1_100.0);
    let dw = 2.0 * PI * 100.0 / 48_000.0;
    let gd_samples = -(p2 - p1) / dw;
    assert!(
        (gd_samples - 40.0).abs() < 0.5,
        "group-delay sign/scale wrong: {gd_samples} samples (phases {p1}, {p2})"
    );
}
