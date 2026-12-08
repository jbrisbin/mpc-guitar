//! MPC Guitar audio processing:
//! touch wah -> split drive -> IR convolution -> wet gain -> tone (bypassed at 20 kHz) -> tremolo -> reverse -> dry/wet mix.
//!
//! The convolver is zero-latency and uniformly partitioned:
//! * the first `PARTITION` taps of the IR run as a direct-form FIR every sample;
//! * the rest of the IR runs as overlap-save FFT convolution, one partition of
//!   input at a time, through a frequency-domain delay line (FDL). Because the
//!   first FFT partition only contributes `PARTITION` samples later, the FFT's
//!   block latency is hidden behind the direct-form head.
//!
//! Stereo is packed into one complex signal (left = real, right = imaginary).
//! The IR is real, so a single complex convolution yields both channels.
//!
//! Memory: the C++ shell owns everything. This crate is `no_std`, links no
//! allocator, and sizes the buffers it needs (`mpc_guitar_ir_floats`,
//! `mpc_guitar_dsp_workspace_floats`) so the shell can allocate them outside
//! the audio thread. Processing allocates nothing.
#![cfg_attr(all(not(test), not(feature = "harness"), panic = "abort"), no_std)]

#[cfg(test)]
extern crate std;

mod fft;

use core::mem::{align_of, size_of};

use fft::{Complex, FFT_SIZE, Fft};

/// Direct-form head length and FFT partition length, in samples.
/// 128 balances the per-sample FIR head against FFT work for cabinet IRs of a
/// few thousand to ~20k samples.
pub const PARTITION: usize = 128;

/// Crossfade length when the selected IR changes (4 partitions, ~12 ms).
const FADE_SAMPLES: u32 = 4 * PARTITION as u32;

/// Opaque storage reserved by the C++ shell. Keep equal to
/// MPC_GUITAR_DSP_STATE_BYTES in src/mpc_guitar_dsp.h.
const STATE_BYTES: usize = 16384;
const _: () = assert!(size_of::<MpcGuitarDsp>() <= STATE_BYTES);
const _: () = assert!(align_of::<MpcGuitarDsp>() <= 16);

// Use the C math library. No Rust dependencies, allocator, or std runtime are
// linked into the plugin.
#[cfg_attr(unix, link(name = "m"))]
unsafe extern "C" {
    fn expf(value: f32) -> f32;
    fn powf(base: f32, exponent: f32) -> f32;
    pub(crate) fn sin(value: f64) -> f64;
    pub(crate) fn cos(value: f64) -> f64;
    fn sqrt(value: f64) -> f64;
    fn pow(base: f64, exponent: f64) -> f64;
    fn exp(value: f64) -> f64;
    fn log1p(value: f64) -> f64;
    fn tanh(value: f64) -> f64;
    #[cfg(all(not(test), not(feature = "harness"), panic = "abort"))]
    fn abort() -> !;
}

#[cfg(all(not(test), not(feature = "harness"), panic = "abort"))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    // Never unwind across C++. A panic is a programming error, not DSP control
    // flow; all normal callback operations below are allocation/panic-free.
    unsafe { abort() }
}

// Precompiled core can retain an exception-personality reference in debug
// builds even with panic=abort. This library never unwinds; if an unwinder
// nevertheless enters it, terminate rather than unwinding through the C ABI.
#[cfg(all(not(test), not(feature = "harness"), panic = "abort"))]
#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() -> ! {
    unsafe { abort() }
}

/// A prepared impulse response, filled in by `mpc_guitar_ir_prepare`.
/// `data` points into storage owned by the C++ shell:
/// `PARTITION` time-reversed head taps, then `partitions` FFT spectra of
/// `FFT_SIZE` interleaved complex values each.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct MpcGuitarIr {
    data: *const f32,
    partitions: i32,
}

impl MpcGuitarIr {
    const NONE: Self = Self {
        data: core::ptr::null(),
        partitions: 0,
    };

    fn head(&self) -> &[f32; PARTITION] {
        unsafe { &*(self.data as *const [f32; PARTITION]) }
    }

    fn spectrum(&self, partition: usize) -> &[Complex; FFT_SIZE] {
        unsafe {
            &*(self.data.add(PARTITION + partition * 2 * FFT_SIZE) as *const [Complex; FFT_SIZE])
        }
    }
}

/// The identity IR, used when the shell passes no IR ("Direct").
static DIRAC_HEAD: [f32; PARTITION] = {
    let mut taps = [0.0; PARTITION];
    taps[PARTITION - 1] = 1.0; // head taps are stored time-reversed
    taps
};

fn dirac() -> MpcGuitarIr {
    MpcGuitarIr {
        data: DIRAC_HEAD.as_ptr(),
        partitions: 0,
    }
}

/// Number of FFT partitions needed after the direct-form head.
fn tail_partitions(frames: i32) -> usize {
    (frames.max(0) as usize)
        .saturating_sub(PARTITION)
        .div_ceil(PARTITION)
}

/// Stereo-linked envelope and independent TPT low-pass filters. The filter
/// equations are ported from the MIT-licensed SDK dsp/svf.h (Andy Simper).
/// Precompute the logarithmic cutoff/tan mapping: no transcendentals per sample.
#[repr(C)]
struct TouchWah {
    envelope: f32,
    sensitivity: f32,
    sweep: f32,
    blend: f32,
    attack: f32,
    release: f32,
    smoothing: f32,
    cutoff: [f32; 129],
    integrators: [[f32; 2]; 2],
}

impl TouchWah {
    fn prepare(&mut self, sample_rate: f32) {
        self.attack = 1.0 - unsafe { expf(-1.0 / (0.003 * sample_rate)) };
        self.release = 1.0 - unsafe { expf(-1.0 / (0.120 * sample_rate)) };
        self.smoothing = 1.0 - unsafe { expf(-1.0 / (0.005 * sample_rate)) };
        for (i, value) in self.cutoff.iter_mut().enumerate() {
            let hz =
                (350.0 * unsafe { powf(3000.0 / 350.0, i as f32 / 128.0) }).min(0.45 * sample_rate);
            let angle = core::f64::consts::PI * hz as f64 / sample_rate as f64;
            *value = (unsafe { sin(angle) / cos(angle) }) as f32;
        }
    }

    fn reset(&mut self, sensitivity: f32, sweep: f32) {
        self.envelope = 0.0;
        self.sensitivity = db_to_gain(-6.0 + sensitivity * 0.48);
        self.sweep = sweep * 0.01;
        self.blend = (sweep * 0.2).min(1.0);
        self.integrators = [[0.0; 2]; 2];
    }

    fn process(&mut self, input: [f32; 2], sensitivity: f32, sweep: f32) -> [f32; 2] {
        self.sensitivity += self.smoothing * (sensitivity - self.sensitivity);
        self.sweep += self.smoothing * (sweep - self.sweep);
        let blend = (sweep * 20.0).min(1.0);
        self.blend += self.smoothing * (blend - self.blend);
        // Reach an exact bypass after the release ramp, not a permanent residue.
        if blend == 0.0 && self.blend < 1.0e-7 {
            self.blend = 0.0;
        }

        let level = input[0].abs().max(input[1].abs());
        let coefficient = if level > self.envelope {
            self.attack
        } else {
            self.release
        };
        self.envelope = kill_denormal(self.envelope + coefficient * (level - self.envelope));
        // Reserve substantial travel for 75–100 instead of flattening at the top.
        let depth = self.sweep * self.sweep;
        let position = (self.envelope * self.sensitivity).min(1.0) * depth * 128.0;
        let index = (position as usize).min(127);
        let fraction = position - index as f32;
        let g = self.cutoff[index] + fraction * (self.cutoff[index + 1] - self.cutoff[index]);
        let k = 1.0 / 2.5; // Fixed Q = 2.5 for a more pronounced wah vowel.
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let mut output = input;
        for channel in 0..2 {
            let state = &mut self.integrators[channel];
            let v3 = input[channel] - state[1];
            let v1 = a1 * state[0] + a2 * v3;
            let low = state[1] + a2 * state[0] + a3 * v3;
            state[0] = kill_denormal(2.0 * v1 - state[0]);
            state[1] = kill_denormal(2.0 * low - state[1]);
            output[channel] += self.blend * (low - input[channel]);
        }
        output
    }
}

/// Halfband low-pass used to run the clipper at 2×. `hist[0]` is the newest
/// sample. The cascade of up and down is a 16-sample delay at the base rate,
/// and the low band is delayed by the same amount so the crossover still sums.
const OS_TAPS: usize = 33;
const OS_DELAY: usize = 16;
const OS_COEF: [f32; OS_TAPS] = [
    0.0,
    -0.0216497154,
    0.0,
    0.0249804409,
    0.0,
    -0.0295223392,
    0.0,
    0.0360828591,
    0.0,
    -0.0463922474,
    0.0,
    0.0649491463,
    0.0,
    -0.108248577,
    0.0,
    0.324745732,
    0.510109403,
    0.324745732,
    0.0,
    -0.108248577,
    0.0,
    0.0649491463,
    0.0,
    -0.0463922474,
    0.0,
    0.0360828591,
    0.0,
    -0.0295223392,
    0.0,
    0.0249804409,
    0.0,
    -0.0216497154,
    0.0,
];

/// Split-band overdrive before the cab. A 250 Hz Linkwitz-Riley (4th-order)
/// crossover leaves the low band clean; only the high band is soft clipped at
/// 2×, then both bands enter the cab together. Blend moves between the clean
/// and driven high band. Drive Off fades back to the untouched input (exact bypass).
#[repr(C)]
struct Drive {
    /// TPT SVF coefficients (Butterworth, k = sqrt 2), shared by all stages.
    a: [f32; 3],
    /// Per channel: split filter, low-band second stage, high-band second stage.
    integrators: [[[f32; 2]; 3]; 2],
    /// Antiderivative anti-aliasing: previous clipper input and log-cosh value.
    previous: [[f64; 2]; 2],
    /// 2× halfband histories. Index 0 is the newest sample.
    up: [[f32; OS_TAPS]; 2],
    down: [[f32; OS_TAPS]; 2],
    /// Matched delay so the clean bands line up with the oversampled clipper.
    low_z: [[f32; OS_DELAY]; 2],
    high_z: [[f32; OS_DELAY]; 2],
    delay_i: usize,
    /// One-pole low-pass state for the 15 Hz DC block on the clipper output.
    dc_lp: [f32; 2],
    dc_a: f32,
    os_live: bool,
    gain: f32,
    norm: f32,
    blend: f32,
    engaged: f32,
    smoothing: f32,
}

const DRIVE_CROSSOVER_HZ: f32 = 250.0;
/// A high band at this amplitude leaves the clipper at the same amplitude, so
/// raising Drive adds grit rather than mostly adding level.
const DRIVE_REFERENCE: f64 = 0.1;

/// Antiderivative of tanh: ln(cosh(v)), written to avoid overflow.
fn log_cosh(v: f64) -> f64 {
    let a = v.abs();
    a + unsafe { log1p(exp(-2.0 * a)) } - core::f64::consts::LN_2
}

impl Drive {
    fn prepare(&mut self, sample_rate: f32) {
        let angle = core::f64::consts::PI * DRIVE_CROSSOVER_HZ as f64 / sample_rate as f64;
        let g = (unsafe { sin(angle) / cos(angle) }) as f32;
        let a1 = 1.0 / (1.0 + g * (g + core::f32::consts::SQRT_2));
        self.a = [a1, g * a1, g * g * a1];
        self.smoothing = 1.0 - unsafe { expf(-1.0 / (0.010 * sample_rate)) };
        self.dc_a = 1.0 - unsafe { expf(-2.0 * core::f32::consts::PI * 15.0 / sample_rate) };
    }

    fn reset(&mut self) {
        self.integrators = [[[0.0; 2]; 3]; 2];
        self.previous = [[0.0; 2]; 2]; // log_cosh(0) = 0
        self.clear_oversample();
        let (gain, norm) = Self::targets(0.0);
        self.gain = gain;
        self.norm = norm;
        self.blend = 0.0;
        self.engaged = 0.0;
    }

    fn clear_oversample(&mut self) {
        self.up = [[0.0; OS_TAPS]; 2];
        self.down = [[0.0; OS_TAPS]; 2];
        self.low_z = [[0.0; OS_DELAY]; 2];
        self.high_z = [[0.0; OS_DELAY]; 2];
        self.delay_i = 0;
        self.dc_lp = [0.0; 2];
        self.os_live = false;
    }

    /// Clipper pre-gain (Drive 0..100 = 0..40 dB) and its output scale.
    fn targets(drive: f32) -> (f32, f32) {
        let gain = db_to_gain(drive * 0.4);
        let norm = DRIVE_REFERENCE / unsafe { tanh(gain as f64 * DRIVE_REFERENCE) };
        (gain, norm as f32)
    }

    /// One TPT SVF step; returns (low, high).
    fn svf(a: [f32; 3], state: &mut [f32; 2], input: f32) -> (f32, f32) {
        let v3 = input - state[1];
        let v1 = a[0] * state[0] + a[1] * v3;
        let v2 = state[1] + a[1] * state[0] + a[2] * v3;
        state[0] = kill_denormal(2.0 * v1 - state[0]);
        state[1] = kill_denormal(2.0 * v2 - state[1]);
        (v2, input - core::f32::consts::SQRT_2 * v1 - v2)
    }

    /// Drop clipper and crossover memory on a voice that has just gone idle.
    /// Levels are left alone; the next fade copies them.
    fn park(&mut self) {
        self.integrators = [[[0.0; 2]; 3]; 2];
        self.previous = [[0.0; 2]; 2];
        self.clear_oversample();
    }

    fn process_split(&mut self, input: [f32; 2], targets: (f32, f32), blend: f32, on: bool) -> [f32; 2] {
        self.gain += self.smoothing * (targets.0 - self.gain);
        self.norm += self.smoothing * (targets.1 - self.norm);
        self.blend += self.smoothing * (blend - self.blend);
        let engage = if on { 1.0 } else { 0.0 };
        self.engaged += self.smoothing * (engage - self.engaged);
        if !on && self.engaged < 1.0e-7 {
            self.engaged = 0.0;
        }
        if self.engaged == 0.0 && self.os_live {
            self.clear_oversample();
        }
        let mut output = input;
        let delay_i = self.delay_i;
        for channel in 0..2 {
            // Keep the filters running while bypassed, so engaging Drive starts
            // without a filter transient. The clipper is skipped until needed
            // (NaN marks its antiderivative stale) to save CPU while Off.
            let state = &mut self.integrators[channel];
            let (low, high) = Self::svf(self.a, &mut state[0], input[channel]);
            let low = Self::svf(self.a, &mut state[1], low).0;
            let high = Self::svf(self.a, &mut state[2], high).1;
            if self.engaged == 0.0 {
                self.previous[channel] = [(high * self.gain) as f64, f64::NAN];
                continue;
            }
            self.os_live = true;
            let clipped = self.oversample_clip(channel, high);
            let driven = self.dc_block(channel, clipped);
            let low_d = Self::delay_at(&mut self.low_z[channel], delay_i, low);
            let high_d = Self::delay_at(&mut self.high_z[channel], delay_i, high);
            let split = low_d + high_d + self.blend * (driven - high_d);
            output[channel] += self.engaged * (split - input[channel]);
        }
        if self.engaged != 0.0 {
            self.delay_i = (delay_i + 1) % OS_DELAY;
        }
        output
    }

    /// Soft on the whole signal. The dry path takes the halfband's 16-sample
    /// delay so Blend stays aligned while Drive is engaged.
    fn process_full(&mut self, input: [f32; 2], targets: (f32, f32), blend: f32, on: bool) -> [f32; 2] {
        self.smooth(targets, blend, on);
        let mut output = input;
        let delay_i = self.delay_i;
        for channel in 0..2 {
            if self.engaged == 0.0 {
                self.previous[channel] = [(input[channel] * self.gain) as f64, f64::NAN];
                continue;
            }
            self.os_live = true;
            let clipped = self.oversample_clip(channel, input[channel]);
            let driven = self.dc_block(channel, clipped);
            let dry_d = Self::delay_at(&mut self.low_z[channel], delay_i, input[channel]);
            let shaped = dry_d + self.blend * (driven - dry_d);
            output[channel] += self.engaged * (shaped - input[channel]);
        }
        if self.engaged != 0.0 {
            self.delay_i = (delay_i + 1) % OS_DELAY;
        }
        output
    }

    #[inline]
    fn smooth(&mut self, targets: (f32, f32), blend: f32, on: bool) {
        self.gain += self.smoothing * (targets.0 - self.gain);
        self.norm += self.smoothing * (targets.1 - self.norm);
        self.blend += self.smoothing * (blend - self.blend);
        let engage = if on { 1.0 } else { 0.0 };
        self.engaged += self.smoothing * (engage - self.engaged);
        if !on && self.engaged < 1.0e-7 {
            self.engaged = 0.0;
        }
        if self.engaged == 0.0 && self.os_live {
            self.clear_oversample();
        }
    }

    /// One-pole high-pass at 15 Hz. Removes clipper DC and leaves the lows,
    /// which never enter this function, alone.
    #[inline(always)]
    fn dc_block(&mut self, channel: usize, x: f32) -> f32 {
        let y = self.dc_lp[channel] + self.dc_a * (x - self.dc_lp[channel]);
        self.dc_lp[channel] = kill_denormal(y);
        x - self.dc_lp[channel]
    }

    /// Halfband upsample, ADAA tanh at 2×, halfband downsample. The result is
    /// delayed by `OS_DELAY` base-rate samples and scaled by `norm`.
    #[inline(always)]
    fn oversample_clip(&mut self, channel: usize, high: f32) -> f32 {
        let gain = self.gain;
        let even = Self::push_fir(&mut self.up[channel], high) * 2.0 * gain;
        let odd = Self::push_fir(&mut self.up[channel], 0.0) * 2.0 * gain;
        let even = self.clip_adaa(channel, even as f64);
        let odd = self.clip_adaa(channel, odd as f64);
        let y = Self::push_fir(&mut self.down[channel], even);
        let _ = Self::push_fir(&mut self.down[channel], odd);
        y * self.norm
    }

    #[inline(always)]
    fn clip_adaa(&mut self, channel: usize, x: f64) -> f32 {
        let [px, pf] = self.previous[channel];
        let f = log_cosh(x);
        let clipped = if (x - px).abs() < 1.0e-6 {
            unsafe { tanh(0.5 * (x + px)) }
        } else {
            let pf = if pf.is_nan() { log_cosh(px) } else { pf };
            (f - pf) / (x - px)
        };
        self.previous[channel] = [x, f];
        clipped as f32
    }

    #[inline(always)]
    fn push_fir(hist: &mut [f32; OS_TAPS], sample: f32) -> f32 {
        for i in (1..OS_TAPS).rev() {
            hist[i] = hist[i - 1];
        }
        hist[0] = sample;
        let mut acc = 0.0;
        for i in 0..OS_TAPS {
            acc += hist[i] * OS_COEF[i];
        }
        acc
    }

    fn delay_at(z: &mut [f32; OS_DELAY], index: usize, sample: f32) -> f32 {
        let y = z[index];
        z[index] = sample;
        y
    }
}

/// Two Soft voices. Index 0 is Lows Clean (the split clipper). Index 1 is
/// Lows Driven (the same clipper on the full band). Only the sounding voice
/// runs. A Lows change while Drive is engaged crossfades for 10 ms, then the
/// idle voice is parked. Drive Off swaps immediately and stays an exact bypass.
#[repr(C)]
struct DrivePair {
    voices: [Drive; 2],
    /// 0 = Clean, 1 = Driven. Values in between are the linear crossfade.
    mix: f32,
    fade_step: f32,
}

impl DrivePair {
    fn prepare(&mut self, sample_rate: f32) {
        self.voices[0].prepare(sample_rate);
        self.voices[1].prepare(sample_rate);
        self.mix = 0.0;
        self.fade_step = 1.0 / (0.010 * sample_rate);
    }

    fn reset(&mut self) {
        self.voices[0].reset();
        self.voices[1].reset();
        self.mix = 0.0;
    }

    /// Steady Clean or Driven is one voice. The crossfade runs only while `mix` is moving.
    fn process(
        &mut self,
        input: [f32; 2],
        targets: (f32, f32),
        blend: f32,
        on: bool,
        full_band: bool,
    ) -> [f32; 2] {
        let target = if full_band { 1.0 } else { 0.0 };
        // Steady state is one voice and the same call the plugin made before
        // the selector existed. The crossfade runs only while mix is moving.
        if self.mix == target {
            return if target == 0.0 {
                self.voices[0].process_split(input, targets, blend, on)
            } else {
                self.voices[1].process_full(input, targets, blend, on)
            };
        }
        self.process_crossfade(input, targets, blend, on, target)
    }

    fn process_crossfade(
        &mut self,
        input: [f32; 2],
        targets: (f32, f32),
        blend: f32,
        on: bool,
        target: f32,
    ) -> [f32; 2] {
        let active = if self.mix < 0.5 { 0usize } else { 1 };
        let prev = self.mix;
        if !on && self.voices[active].engaged == 0.0 {
            if prev != target {
                let dest = if target == 0.0 { 0usize } else { 1 };
                self.voices[dest].engaged = 0.0;
                self.voices[dest].park();
            }
            self.mix = target;
        } else if prev != target {
            self.mix = if prev < target {
                (prev + self.fade_step).min(target)
            } else {
                (prev - self.fade_step).max(target)
            };
        }
        let now = self.mix;
        if prev == 0.0 && now > 0.0 {
            let (gain, norm, blend, engaged) = {
                let source = &self.voices[0];
                (source.gain, source.norm, source.blend, source.engaged)
            };
            let dest = &mut self.voices[1];
            dest.gain = gain;
            dest.norm = norm;
            dest.blend = blend;
            dest.engaged = engaged;
        } else if prev == 1.0 && now < 1.0 {
            let (gain, norm, blend, engaged) = {
                let source = &self.voices[1];
                (source.gain, source.norm, source.blend, source.engaged)
            };
            let dest = &mut self.voices[0];
            dest.gain = gain;
            dest.norm = norm;
            dest.blend = blend;
            dest.engaged = engaged;
        }
        let output = if now == 0.0 {
            self.voices[0].process_split(input, targets, blend, on)
        } else if now == 1.0 {
            self.voices[1].process_full(input, targets, blend, on)
        } else {
            let clean = self.voices[0].process_split(input, targets, blend, on);
            let driven = self.voices[1].process_full(input, targets, blend, on);
            [
                clean[0] + now * (driven[0] - clean[0]),
                clean[1] + now * (driven[1] - clean[1]),
            ]
        };
        if now == 0.0 && prev != 0.0 {
            self.voices[1].park();
        } else if now == 1.0 && prev != 1.0 {
            self.voices[0].park();
        }
        output
    }
}

// Two complementary triangular windows read completed history backwards.
// Each grain's origin stays fixed for its lifetime (no moving-delay pitch bend).
#[derive(Clone, Copy)]
struct ReverseHeads {
    length: usize,
    age: [usize; 2],
    origin: [usize; 2],
}

impl ReverseHeads {
    fn start(length: usize, write: usize, capacity: usize) -> Self {
        Self {
            length,
            age: [0, length / 2],
            origin: [
                (write + capacity - 1) % capacity,
                (write + capacity - 1 - length / 2) % capacity,
            ],
        }
    }

    unsafe fn read(
        &mut self,
        ring: *mut f32,
        capacity: usize,
        write: usize,
        filled: usize,
    ) -> [f32; 2] {
        let mut out = [0.0; 2];
        for head in 0..2 {
            if self.age[head] == self.length {
                self.age[head] = 0;
                self.origin[head] = (write + capacity - 1) % capacity;
            }
            let phase = self.age[head] as f32 / self.length as f32;
            let window = 1.0 - (2.0 * phase - 1.0).abs();
            let index = (self.origin[head] + capacity - self.age[head]) % capacity;
            // After a reset, only [0, filled) has been overwritten. Treat older
            // history as silence without clearing megabytes on the audio thread.
            if index < filled {
                for (ch, value) in out.iter_mut().enumerate() {
                    *value += window * unsafe { *ring.add(2 * index + ch) };
                }
            }
            self.age[head] += 1;
        }
        out
    }
}

struct ReverseEcho {
    ring: *mut f32,
    capacity: usize,
    write: usize,
    filled: usize,
    heads: [ReverseHeads; 2],
    active: usize,
    fade: usize,
    filter: [f32; 2],
    envelope: f32,
    level: f32,
    feedback: f32,
    duck: f32,
}

impl ReverseEcho {
    fn reset(&mut self) {
        self.clear_history();
        self.envelope = 0.0;
        self.level = 0.0;
        self.feedback = 0.0;
        self.duck = 0.0;
    }

    // Routing changes discard captured audio, not the original-input detector
    // or parameter smoothers. Called only at the wet fade's silent midpoint.
    fn clear_history(&mut self) {
        if self.capacity == 0 {
            return;
        }
        self.write = 0;
        self.filled = 0;
        self.heads = [ReverseHeads::start(2, 0, self.capacity); 2];
        self.heads[0].length = 0; // First duration starts without a transition.
        self.active = 0;
        self.fade = 0;
        self.filter = [0.0; 2];
    }

    fn process(
        &mut self,
        wet: [f32; 2],
        input: [f32; 2],
        length: usize,
        targets: [f32; 3],
        coefficients: [f32; 4],
        fade_frames: usize,
    ) -> [f32; 2] {
        if self.capacity == 0 {
            return wet;
        }
        let [smooth, attack, release, dark] = coefficients;
        self.level += smooth * (targets[0] - self.level);
        self.feedback += smooth * (targets[1] - self.feedback);
        self.duck += smooth * (targets[2] - self.duck);
        if targets[0] == 0.0 && self.level < 1e-7 {
            self.level = 0.0;
        }
        let peak = input[0].abs().max(input[1].abs());
        let envelope_coefficient = if peak > self.envelope {
            attack
        } else {
            release
        };
        self.envelope =
            kill_denormal(self.envelope + envelope_coefficient * (peak - self.envelope));

        // A second pair fades in at a new duration. Never retarget a live read
        // head; repeated automation waits for the current 20 ms fade to finish.
        if self.heads[self.active].length == 0 {
            self.heads = [ReverseHeads::start(length, self.write, self.capacity); 2];
        }
        if self.fade == 0 && self.heads[self.active].length != length {
            self.heads[1 - self.active] = ReverseHeads::start(length, self.write, self.capacity);
            self.fade = fade_frames;
        }
        let mut echo = unsafe {
            self.heads[self.active].read(self.ring, self.capacity, self.write, self.filled)
        };
        if self.fade > 0 {
            let next = unsafe {
                self.heads[1 - self.active].read(self.ring, self.capacity, self.write, self.filled)
            };
            let blend = 1.0 - self.fade as f32 / fade_frames as f32;
            for ch in 0..2 {
                echo[ch] += blend * (next[ch] - echo[ch]);
            }
            self.fade -= 1;
            if self.fade == 0 {
                self.active = 1 - self.active;
            }
        }
        let duck_gain = 1.0 / (1.0 + 24.0 * self.duck * self.envelope);
        let mut out = wet;
        for ch in 0..2 {
            self.filter[ch] = kill_denormal(self.filter[ch] + dark * (echo[ch] - self.filter[ch]));
            // The linear feedback gain cannot exceed .75. Clamp only the
            // feedback contribution as a final overload bound, not the guitar.
            let feedback = (self.filter[ch] * self.feedback).clamp(-4.0, 4.0);
            unsafe { *self.ring.add(2 * self.write + ch) = wet[ch] + feedback };
            out[ch] += self.filter[ch] * self.level * duck_gain;
        }
        self.write = (self.write + 1) % self.capacity;
        self.filled = (self.filled + 1).min(self.capacity);
        out
    }
}

/// Frequency-domain accumulator for the next cabinet tail. Partitions q ≥ 1
/// are mixed across the 128 samples before that tail is needed; q = 0, which
/// needs the newest spectrum, is added on the partition boundary. The played
/// tail matches a full `compute_tail` when the IR has not just changed.
#[repr(C)]
struct TailPrep {
    acc: [Complex; FFT_SIZE],
    next_q: u16,
    parts: u16,
    ir: *const f32,
    active: bool,
}

impl TailPrep {
    fn begin(&mut self, ir: &MpcGuitarIr, slots: usize) {
        self.acc = [Complex::ZERO; FFT_SIZE];
        let parts = (ir.partitions.max(0) as usize).min(slots);
        self.parts = parts as u16;
        self.next_q = 1;
        self.ir = ir.data;
        self.active = true;
    }

    fn ready(&self, ir: &MpcGuitarIr) -> bool {
        self.active && self.ir == ir.data && self.next_q >= self.parts
    }

    fn clear(&mut self) {
        self.active = false;
        self.next_q = 0;
        self.parts = 0;
        self.ir = core::ptr::null();
    }
}

/// DSP state. The C++ shell reserves `STATE_BYTES` of aligned storage for it
/// and never looks inside; only Rust interprets the layout.
#[repr(C)]
pub struct MpcGuitarDsp {
    sample_rate: f32,
    filters: [f32; 2],
    gain: f32,
    mix: f32,
    wah: TouchWah,
    drive: DrivePair,
    trem_phase: f64,
    trem_gain: f64,
    reverse: ReverseEcho,
    trem_after: bool,
    routing_ready: bool,
    routing_gain: f32,
    /// 10 ms one-pole for Gain and Mix. Set in prepare; reset does not clear it.
    gain_smooth: f32,
    /// Instantaneous tone cutoff in Hz. 20 kHz means the one-pole is bypassed.
    tone_hz: f32,
    /// Host Tone at the previous block, and the slope that produced it.
    tone_last_target: f32,
    tone_last_frames: u32,
    tone_slope: f32,
    /// False after prepare/reset so the next block snaps to the current Tone.
    tone_ready: bool,

    /// Sample index within the current partition; also the history write index.
    position: usize,
    /// Crossfade samples remaining (from `previous` to `current`).
    fade: u32,
    current: MpcGuitarIr,
    previous: MpcGuitarIr,

    /// Frequency-domain delay line of input spectra (shell-owned workspace).
    fdl: *mut [Complex; FFT_SIZE],
    fdl_slots: usize,
    fdl_head: usize,

    /// Per-channel input history, written twice so the last `PARTITION`
    /// samples are always contiguous for the direct-form head.
    history: [[f32; 2 * PARTITION]; 2],
    /// Current and previous input partitions (stereo packed as complex).
    block: [Complex; PARTITION],
    previous_block: [Complex; PARTITION],
    /// FFT-tail output for the partition being played, for each IR.
    tail: [Complex; PARTITION],
    previous_tail: [Complex; PARTITION],
    scratch: [Complex; FFT_SIZE],
    fft: Fft,
    /// Work for the tail that will play on the next partition.
    prep: TailPrep,
}

impl MpcGuitarDsp {
    fn clear_audio(&mut self) {
        self.filters = [0.0; 2];
        self.position = 0;
        self.fade = 0;
        self.current = MpcGuitarIr::NONE;
        self.previous = MpcGuitarIr::NONE;
        self.fdl_head = 0;
        self.history = [[0.0; 2 * PARTITION]; 2];
        self.block = [Complex::ZERO; PARTITION];
        self.previous_block = [Complex::ZERO; PARTITION];
        self.tail = [Complex::ZERO; PARTITION];
        self.previous_tail = [Complex::ZERO; PARTITION];
        self.prep.clear();
        if self.fdl_slots > 0 {
            unsafe { core::ptr::write_bytes(self.fdl, 0, self.fdl_slots) };
        }
    }

    /// Convolve one stereo sample with `requested`. IR changes are latched on
    /// partition boundaries and crossfaded; the shared FDL means the new IR's
    /// output is exact from the moment it is latched.
    #[inline]
    fn convolve(&mut self, input: [f32; 2], requested: &MpcGuitarIr) -> [f32; 2] {
        if self.current.data.is_null() {
            // First sample after prepare/reset: no history, nothing to fade.
            self.current = *requested;
        }
        let p = self.position;
        for (channel, &x) in input.iter().enumerate() {
            self.history[channel][p] = x;
            self.history[channel][p + PARTITION] = x;
        }

        let mut wet = head(&self.history, p, self.current.head());
        wet[0] += self.tail[p].re;
        wet[1] += self.tail[p].im;
        if self.fade > 0 {
            let mut old = head(&self.history, p, self.previous.head());
            old[0] += self.previous_tail[p].re;
            old[1] += self.previous_tail[p].im;
            let amount = 1.0 - self.fade as f32 / FADE_SAMPLES as f32;
            for channel in 0..2 {
                wet[channel] = old[channel] + (wet[channel] - old[channel]) * amount;
            }
            self.fade -= 1;
        }

        self.block[p] = Complex::new(input[0], input[1]);
        // Finish every precomputable tail partition before the boundary, which
        // only has to fold in the spectrum completed on this sample.
        self.spread_tail(PARTITION - p);
        self.position += 1;
        if self.position == PARTITION {
            self.position = 0;
            self.partition_boundary(requested);
        }
        wet
    }

    /// A full partition of input is available: transform it, push it into the
    /// FDL, and finish the FFT tail for the next partition.
    fn partition_boundary(&mut self, requested: &MpcGuitarIr) {
        // Overlap-save input: previous partition followed by the new one.
        self.scratch[..PARTITION].copy_from_slice(&self.previous_block);
        self.scratch[PARTITION..].copy_from_slice(&self.block);
        self.previous_block = self.block;
        self.fft.forward(&mut self.scratch);

        let latched = self.fade == 0 && requested.data != self.current.data;
        if latched {
            self.previous = self.current;
            self.current = *requested;
            self.fade = FADE_SAMPLES;
        }
        // The spread accumulator used the IR from before this boundary. An IR
        // change or an in-progress crossfade recomputes the tail in one go.
        let spread = !latched && self.fade == 0 && self.prep.ready(&self.current);
        if spread {
            if self.prep.parts > 0 {
                let h = self.current.spectrum(0);
                mac_spectrum(&mut self.prep.acc, &self.scratch, h);
            }
            self.push_spectrum();
            self.write_prep_tail();
        } else {
            self.push_spectrum();
            let current = self.current;
            self.compute_tail(&current, false);
            if self.fade > 0 {
                let previous = self.previous;
                self.compute_tail(&previous, true);
            }
        }
        if self.fade == 0 {
            self.prep.begin(&self.current, self.fdl_slots);
        } else {
            self.prep.clear();
        }
    }

    fn push_spectrum(&mut self) {
        if self.fdl_slots > 0 {
            self.fdl_head = (self.fdl_head + 1) % self.fdl_slots;
            unsafe { *self.fdl.add(self.fdl_head) = self.scratch };
        }
    }

    fn write_prep_tail(&mut self) {
        if self.prep.parts == 0 {
            self.tail = [Complex::ZERO; PARTITION];
            return;
        }
        self.scratch = self.prep.acc;
        self.fft.inverse_unscaled(&mut self.scratch);
        self.tail.copy_from_slice(&self.scratch[PARTITION..]);
    }

    /// Mix IR partitions that do not need the spectrum still being recorded.
    fn spread_tail(&mut self, samples_left: usize) {
        if !self.prep.active || self.fdl_slots == 0 || self.prep.next_q >= self.prep.parts {
            return;
        }
        let ir = self.current;
        let left = (self.prep.parts - self.prep.next_q) as usize;
        let n = left.div_ceil(samples_left.max(1));
        let head = self.fdl_head;
        let slots = self.fdl_slots;
        let fdl = self.fdl;
        for _ in 0..n {
            let q = self.prep.next_q as usize;
            let slot = (head + slots - (q - 1)) % slots;
            let input = unsafe { &*fdl.add(slot) };
            let h = ir.spectrum(q);
            mac_spectrum(&mut self.prep.acc, input, h);
            self.prep.next_q += 1;
        }
    }

    fn compute_tail(&mut self, ir: &MpcGuitarIr, into_previous: bool) {
        let acc = &mut self.scratch;
        *acc = [Complex::ZERO; FFT_SIZE];
        let partitions = (ir.partitions.max(0) as usize).min(self.fdl_slots);
        for q in 0..partitions {
            // Tail partition q (IR samples (q+1)*P ..) meets the input
            // spectrum from q partitions ago.
            let slot = (self.fdl_head + self.fdl_slots - q) % self.fdl_slots;
            let input = unsafe { &*self.fdl.add(slot) };
            mac_spectrum(acc, input, ir.spectrum(q));
        }
        let out = if into_previous {
            &mut self.previous_tail
        } else {
            &mut self.tail
        };
        if partitions == 0 {
            *out = [Complex::ZERO; PARTITION];
            return;
        }
        self.fft.inverse_unscaled(acc);
        // The 1/N scale is folded into the IR spectra.
        out.copy_from_slice(&acc[PARTITION..]);
    }
}

fn mac_spectrum(
    acc: &mut [Complex; FFT_SIZE],
    input: &[Complex; FFT_SIZE],
    h: &[Complex; FFT_SIZE],
) {
    for ((a, x), h) in acc.iter_mut().zip(input.iter()).zip(h.iter()) {
        *a += *x * *h;
    }
}

/// Direct-form FIR over the last `PARTITION` samples of both channels.
#[inline(always)]
fn head(history: &[[f32; 2 * PARTITION]; 2], p: usize, taps: &[f32; PARTITION]) -> [f32; 2] {
    let mut out = [0.0; 2];
    for (channel, value) in out.iter_mut().enumerate() {
        let window = &history[channel][p + 1..p + 1 + PARTITION];
        // Independent accumulators let the compiler vectorise the sum.
        let mut acc = [0.0f32; 4];
        for (w, t) in window
            .as_chunks::<4>()
            .0
            .iter()
            .zip(taps.as_chunks::<4>().0)
        {
            for i in 0..4 {
                acc[i] += w[i] * t[i];
            }
        }
        *value = (acc[0] + acc[1]) + (acc[2] + acc[3]);
    }
    out
}

/// True for a usable sample rate (positive; false for NaN).
fn is_rate(rate: f32) -> bool {
    rate > 0.0
}

fn db_to_gain(db: f32) -> f32 {
    unsafe { powf(10.0, db / 20.0) }
}

/// One-pole smoother coefficient for a time constant in seconds.
fn time_coeff(seconds: f32, sample_rate: f32) -> f32 {
    if !(sample_rate > 0.0) {
        return 1.0;
    }
    1.0 - unsafe { expf(-1.0 / (seconds * sample_rate)) }
}

/// Snap subnormal and tiny state so recursive filters cannot sit in the
/// denormal range. 1e-15 is about −300 dB; it does not move audible audio.
#[inline(always)]
fn kill_denormal(value: f32) -> f32 {
    if value.abs() < 1.0e-15 { 0.0 } else { value }
}

/// Move `current` toward `target`. Close enough snaps, so a held knob is exact.
#[inline(always)]
fn approach(current: &mut f32, target: f32, coeff: f32) {
    let delta = target - *current;
    if delta.abs() < 1.0e-7 {
        *current = target;
    } else {
        *current += coeff * delta;
    }
}

/// FTZ+DAZ. x86 uses MXCSR; AArch64 FPCR.FZ and AArch32 FPSCR.FZ flush both
/// denormal inputs and outputs. Called on the audio thread because the host
/// can clear these flags between callbacks.
fn enable_flush_to_zero() {
    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    unsafe {
        let mut mxcsr: u32 = 0;
        core::arch::asm!(
            "stmxcsr [{ptr}]",
            ptr = in(reg) &mut mxcsr,
            options(nostack, preserves_flags)
        );
        let updated = mxcsr | 0x8040; // FTZ (bit 15) and DAZ (bit 6)
        if updated != mxcsr {
            core::arch::asm!(
                "ldmxcsr [{ptr}]",
                ptr = in(reg) &updated,
                options(nostack, preserves_flags)
            );
        }
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        let mut fpcr: u64;
        core::arch::asm!(
            "mrs {fpcr}, fpcr",
            fpcr = out(reg) fpcr,
            options(nostack, preserves_flags)
        );
        let updated = fpcr | (1 << 24); // FZ: flush denormal inputs and outputs
        if updated != fpcr {
            core::arch::asm!(
                "msr fpcr, {fpcr}",
                fpcr = in(reg) updated,
                options(nostack, preserves_flags)
            );
        }
    }
    #[cfg(target_arch = "arm")]
    unsafe {
        let mut fpscr: u32;
        core::arch::asm!(
            "vmrs {fpscr}, fpscr",
            fpscr = out(reg) fpscr,
            options(nostack, preserves_flags)
        );
        let updated = fpscr | (1 << 24);
        if updated != fpscr {
            core::arch::asm!(
                "vmsr fpscr, {fpscr}",
                fpscr = in(reg) updated,
                options(nostack, preserves_flags)
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Sizing (callable any time)
// ---------------------------------------------------------------------------

/// Bytes Rust needs for `MpcGuitarDsp`; the shell checks this fits its storage.
#[unsafe(no_mangle)]
pub extern "C" fn mpc_guitar_dsp_state_bytes() -> i32 {
    size_of::<MpcGuitarDsp>() as i32
}

/// Floats of workspace (the FDL) needed to convolve IRs up to `max_ir_frames`.
#[unsafe(no_mangle)]
pub extern "C" fn mpc_guitar_dsp_workspace_floats(max_ir_frames: i32) -> i32 {
    (tail_partitions(max_ir_frames) * FFT_SIZE * 2) as i32
}

/// Floats of storage needed for one prepared IR of `frames` samples.
#[unsafe(no_mangle)]
pub extern "C" fn mpc_guitar_ir_floats(frames: i32) -> i32 {
    (PARTITION + tail_partitions(frames) * FFT_SIZE * 2) as i32
}

/// Length of an IR of `frames` samples after resampling between rates.
#[unsafe(no_mangle)]
pub extern "C" fn mpc_guitar_ir_resampled_frames(frames: i32, src_rate: f32, dst_rate: f32) -> i32 {
    if frames <= 0 || !is_rate(src_rate) || !is_rate(dst_rate) {
        return 0;
    }
    if src_rate == dst_rate {
        return frames;
    }
    let exact = frames as f64 * dst_rate as f64 / src_rate as f64;
    let whole = exact as i64;
    (if (whole as f64) < exact {
        whole + 1
    } else {
        whole
    })
    .max(1) as i32
}

// ---------------------------------------------------------------------------
// IR preparation (NOT real-time: call from the constructor or prepare)
// ---------------------------------------------------------------------------

/// Resample an IR with a Blackman-windowed sinc (band-limited when
/// downsampling). Output overall level is irrelevant: `mpc_guitar_ir_prepare`
/// normalises the level afterwards.
///
/// # Safety
/// `src` must be readable for `src_frames` samples and `dst` writable for
/// `dst_frames` samples; they must not overlap. Not real-time safe.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_ir_resample(
    src: *const f32,
    src_frames: i32,
    src_rate: f32,
    dst: *mut f32,
    dst_frames: i32,
    dst_rate: f32,
) {
    if dst_frames <= 0 || dst.is_null() {
        return;
    }
    let dst = unsafe { core::slice::from_raw_parts_mut(dst, dst_frames as usize) };
    if src.is_null() || src_frames <= 0 || !is_rate(src_rate) || !is_rate(dst_rate) {
        dst.fill(0.0);
        return;
    }
    let src = unsafe { core::slice::from_raw_parts(src, src_frames as usize) };
    if src_rate == dst_rate {
        for (i, out) in dst.iter_mut().enumerate() {
            *out = src.get(i).copied().unwrap_or(0.0);
        }
        return;
    }

    const ZERO_CROSSINGS: f64 = 16.0;
    let ratio = src_rate as f64 / dst_rate as f64; // source samples per output sample
    let cutoff = if ratio > 1.0 { 1.0 / ratio } else { 1.0 }; // relative to source Nyquist
    let half_width = ZERO_CROSSINGS / cutoff;
    let pi = core::f64::consts::PI;
    let last = src.len() as i64 - 1;
    for (n, out) in dst.iter_mut().enumerate() {
        let centre = n as f64 * ratio;
        let first = ((centre - half_width) as i64).max(0);
        let end = ((centre + half_width) as i64 + 1).min(last);
        let mut acc = 0.0f64;
        let mut k = first;
        while k <= end {
            let d = centre - k as f64;
            if d.abs() < half_width {
                let x = pi * cutoff * d;
                let sinc = if x.abs() < 1e-9 {
                    1.0
                } else {
                    (unsafe { sin(x) }) / x
                };
                let t = d / half_width; // -1..1
                let window =
                    0.42 + 0.5 * unsafe { cos(pi * t) } + 0.08 * unsafe { cos(2.0 * pi * t) };
                acc += src[k as usize] as f64 * cutoff * sinc * window;
            }
            k += 1;
        }
        *out = acc as f32;
    }
}

/// Guitar band used for level normalisation, and how many log-spaced
/// frequencies sample it (equal weight per octave, like pink noise).
const BAND_LOW_HZ: f64 = 80.0;
const BAND_HIGH_HZ: f64 = 8000.0;
const BAND_POINTS: usize = 48;

/// Mean power gain |H(f)|^2 of `samples` over the guitar band (Goertzel at
/// each log-spaced frequency). A unit impulse gives exactly 1.
fn band_power(samples: &[f32], sample_rate: f64) -> f64 {
    let high = if BAND_HIGH_HZ < 0.45 * sample_rate {
        BAND_HIGH_HZ
    } else {
        0.45 * sample_rate
    };
    let mut total = 0.0;
    for i in 0..BAND_POINTS {
        let t = i as f64 / (BAND_POINTS - 1) as f64;
        let hz = BAND_LOW_HZ * unsafe { pow(high / BAND_LOW_HZ, t) };
        let coeff = 2.0 * unsafe { cos(2.0 * core::f64::consts::PI * hz / sample_rate) };
        let (mut s1, mut s2) = (0.0f64, 0.0f64);
        for &x in samples {
            let s = x as f64 + coeff * s1 - s2;
            s2 = s1;
            s1 = s;
        }
        total += s1 * s1 + s2 * s2 - coeff * s1 * s2;
    }
    total / BAND_POINTS as f64
}

/// Normalise an IR to 0 dB average gain over the guitar band (80 Hz–8 kHz,
/// equal weight per octave), so cabinets play at about the input's level and
/// at similar levels to each other. Then split it into the direct-form head
/// and FFT partitions and write it to `storage` (see `MpcGuitarIr`). Returns 1
/// on success, 0 if `storage_floats` is smaller than `mpc_guitar_ir_floats`.
/// `sample_rate` is the rate of `samples` (the host rate after resampling).
///
/// # Safety
/// `out` must be writable; `storage` writable for `storage_floats` floats and
/// kept alive (unmoved) while the IR is in use; `samples` readable for
/// `frames` samples. Not real-time safe.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_ir_prepare(
    out: *mut MpcGuitarIr,
    storage: *mut f32,
    storage_floats: i32,
    samples: *const f32,
    frames: i32,
    sample_rate: f32,
) -> i32 {
    let frames = if samples.is_null() { 0 } else { frames.max(0) };
    let needed = mpc_guitar_ir_floats(frames);
    if out.is_null() || storage.is_null() || storage_floats < needed {
        return 0;
    }
    let storage = unsafe { core::slice::from_raw_parts_mut(storage, needed as usize) };
    let samples = if frames > 0 {
        unsafe { core::slice::from_raw_parts(samples, frames as usize) }
    } else {
        &[]
    };

    let power = if is_rate(sample_rate) {
        band_power(samples, sample_rate as f64)
    } else {
        0.0
    };
    let scale = if power > 1e-30 {
        1.0 / unsafe { sqrt(power) }
    } else {
        1.0 // silent in the guitar band: leave as is
    };
    let tap = |i: usize| samples.get(i).map_or(0.0, |&s| (s as f64 * scale) as f32);

    let (head, spectra) = storage.split_at_mut(PARTITION);
    for (i, h) in head.iter_mut().enumerate() {
        *h = tap(PARTITION - 1 - i);
    }

    let fft = Fft::new();
    let mut buffer = [Complex::ZERO; FFT_SIZE];
    let inverse_scale = 1.0 / FFT_SIZE as f32;
    for (p, spectrum) in spectra
        .as_chunks_mut::<{ 2 * FFT_SIZE }>()
        .0
        .iter_mut()
        .enumerate()
    {
        let start = PARTITION * (p + 1);
        for (k, b) in buffer.iter_mut().enumerate() {
            *b = if k < PARTITION {
                Complex::new(tap(start + k) * inverse_scale, 0.0)
            } else {
                Complex::ZERO
            };
        }
        fft.forward(&mut buffer);
        for (k, b) in buffer.iter().enumerate() {
            spectrum[2 * k] = b.re;
            spectrum[2 * k + 1] = b.im;
        }
    }

    unsafe {
        out.write(MpcGuitarIr {
            data: storage.as_ptr(),
            partitions: tail_partitions(frames) as i32,
        });
    }
    1
}

// ---------------------------------------------------------------------------
// Lifecycle and audio
// ---------------------------------------------------------------------------

/// Initialise all state and bind the FDL workspace before playback starts.
///
/// # Safety
/// `state` must point to exclusively owned, 16-byte aligned, writable storage
/// of at least `mpc_guitar_dsp_state_bytes()` bytes. `workspace` must be null
/// or writable for `workspace_floats` floats and stay alive until the next
/// prepare. `sample_rate` must be a valid positive host audio sample rate.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_dsp_prepare(
    state: *mut MpcGuitarDsp,
    sample_rate: f32,
    workspace: *mut f32,
    workspace_floats: i32,
    gain_db: f32,
    mix_percent: f32,
    wah_sensitivity: f32,
    wah_sweep: f32,
) {
    // All-zero bytes are a valid state (null pointers, zero numbers), so
    // zero first, then initialise in place: the shell's storage does not need
    // to have been initialised by Rust yet.
    unsafe { state.write_bytes(0, 1) };
    let state = unsafe { &mut *state };
    enable_flush_to_zero();
    state.sample_rate = sample_rate;
    state.gain_smooth = time_coeff(0.010, sample_rate);
    state.wah.prepare(sample_rate);
    state.drive.prepare(sample_rate);
    state.fft.init();
    if !workspace.is_null() && workspace_floats > 0 {
        state.fdl = workspace as *mut [Complex; FFT_SIZE];
        state.fdl_slots = workspace_floats as usize / (2 * FFT_SIZE);
    }
    unsafe { mpc_guitar_dsp_reset(state, gain_db, mix_percent, wah_sensitivity, wah_sweep) };
}

/// Clear all audio history and snap smoothers to the current parameter values.
///
/// # Safety
/// `state` must have been prepared and be exclusively owned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_dsp_reset(
    state: *mut MpcGuitarDsp,
    gain_db: f32,
    mix_percent: f32,
    wah_sensitivity: f32,
    wah_sweep: f32,
) {
    let state = unsafe { &mut *state };
    state.clear_audio();
    state.gain = db_to_gain(gain_db);
    state.mix = mix_percent * 0.01;
    state.wah.reset(wah_sensitivity, wah_sweep);
    state.drive.reset();
    state.trem_phase = 0.0;
    state.trem_gain = 1.0;
    state.reverse.reset();
    state.routing_ready = false;
    state.routing_gain = 1.0;
    state.tone_ready = false;
}

/// Bind interleaved stereo history allocated by the shell, outside processing.
/// # Safety
/// State is prepared; ring is exclusively owned writable storage for
/// `capacity * 2` floats, capacity >= 2 * maximum slice frames + 2, alive until prepare.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_reverse_prepare(
    state: *mut MpcGuitarDsp,
    ring: *mut f32,
    capacity: i32,
) {
    let reverse = unsafe { &mut (*state).reverse };
    reverse.ring = ring;
    reverse.capacity = capacity as usize;
    reverse.reset();
}

/// Process planar audio, including input/output buffers that alias in place.
/// Missing input channels are silence. At most two output channels are used.
/// `ir` selects the impulse response (null = "Direct", no convolution).
///
/// # Safety
/// `state` must be exclusively owned, prepared state, separate from buffers.
/// `ir` must be null or point to an IR from `mpc_guitar_ir_prepare` whose
/// storage is alive and whose length fits the workspace given to prepare.
/// `outputs` must contain `min(num_outputs, 2)` valid writable channel pointers
/// with `frames` samples each. Inputs may be null; otherwise the pointer array
/// must contain `num_inputs` entries, each null or readable for `frames` samples.
/// Channels must be disjoint except for corresponding input/output aliasing.
/// Counts must be nonnegative; parameters must be finite and in manifest range.
/// `trem_hz` is nonnegative; `trem_phase` is negative for free running or a
/// host-derived phase in [0, 1) at the first sample of this block.
/// Reverse seconds must be .05..2 and fit the bound history; the three reverse
/// amounts are 0..100. Bind history with mpc_guitar_reverse_prepare to enable it.
/// `trem_after` is 0 for the original order, 1 to pulse the complete echo output.
/// `drive` and `drive_blend` are 0..100; Drive zero fades to exact bypass.
/// `drive_model` selects the clip. Phase 1 publishes only Soft, so every index
/// is Soft. `drive_lows` is 0 for the 250 Hz split (Clean) and nonzero for
/// full-band Soft (Driven). A Lows change while Drive is on crossfades for
/// 10 ms. Drive Off swaps Lows immediately.
/// The SDK shell guarantees these contracts. No slices are formed over audio
/// buffers: simultaneous Rust input/output references would forbid in-place use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_dsp_process(
    state: *mut MpcGuitarDsp,
    ir: *const MpcGuitarIr,
    inputs: *const *const f32,
    outputs: *const *mut f32,
    num_inputs: i32,
    num_outputs: i32,
    frames: i32,
    gain_db: f32,
    tone_hz: f32,
    mix_percent: f32,
    wah_sensitivity: f32,
    wah_sweep: f32,
    trem_hz: f64,
    trem_depth: f32,
    trem_phase: f64,
    reverse_seconds: f32,
    reverse_repeats: f32,
    reverse_duck: f32,
    reverse_level: f32,
    trem_after: i32,
    drive: f32,
    drive_blend: f32,
    drive_model: i32,
    drive_lows: i32,
) {
    let _ = drive_model; // Only Soft exists. The index is accepted so the ABI can grow by appending.
    enable_flush_to_zero();
    let state = unsafe { &mut *state };
    let drive_targets = Drive::targets(drive);
    let trem_after = trem_after != 0;
    if !state.routing_ready {
        state.trem_after = trem_after;
        state.routing_ready = true;
    }
    // 10 ms down + 10 ms up, independent of host block size. A newer request
    // can reverse the ramp; incompatible echo history is cleared only at zero.
    let routing_step = 1.0 / (0.010 * state.sample_rate);
    let requested = if ir.is_null() {
        dirac()
    } else {
        unsafe { *ir }
    };
    let channels = num_outputs.clamp(0, 2) as usize;
    let target_gain = db_to_gain(gain_db);
    let target_mix = mix_percent * 0.01;
    let target_sensitivity = db_to_gain(-6.0 + wah_sensitivity * 0.48);
    let target_sweep = wah_sweep * 0.01;
    // Avoid f32::clamp's panic path; keeps unwinding code out of the DSP.
    // Tone 100 is the parameter maximum, 20 kHz: that position bypasses the
    // one-pole so Clean is full-bandwidth at every sample rate. Lower settings
    // stay on the same one-pole, limited below Nyquist.
    let upper = 0.45 * state.sample_rate;
    let tone_bypass = tone_hz >= 20_000.0;
    let cutoff_target = if tone_bypass {
        20_000.0
    } else if tone_hz < 10.0 {
        10.0
    } else if tone_hz > upper {
        upper
    } else {
        tone_hz
    };
    // A held Tone uses one coefficient for the whole block, identical to the
    // original one-pole. While Tone is moving, continue the per-sample slope
    // implied by the last two host values so a block-rate update does not step.
    let tone_block = frames.max(0);
    // `tone_arrive` is set when this block should land on the host target
    // (a new gesture). An ongoing ramp instead keeps a steady per-sample slope.
    let (tone_held, mut tone_cursor, tone_step, tone_arrive) = if !state.tone_ready {
        state.tone_hz = cutoff_target;
        state.tone_last_target = cutoff_target;
        state.tone_last_frames = tone_block.max(1) as u32;
        state.tone_slope = 0.0;
        state.tone_ready = true;
        (true, cutoff_target, 0.0, false)
    } else {
        let prev = state.tone_last_frames.max(1) as f32;
        let slope = (cutoff_target - state.tone_last_target) / prev;
        // A steady sweep stays near the previous per-sample slope. A knob jump does
        // not, and must approach the new cutoff without running past it.
        let consistent = (slope - state.tone_slope).abs() <= state.tone_slope.abs() * 0.5 + 1.0;
        state.tone_last_target = cutoff_target;
        state.tone_last_frames = tone_block.max(1) as u32;
        state.tone_slope = slope;
        if slope == 0.0 && (state.tone_hz - cutoff_target).abs() < 1.0e-3 {
            state.tone_hz = cutoff_target;
            (true, cutoff_target, 0.0, false)
        } else if consistent {
            // Host target is the cutoff at the first sample; keep moving at `slope`.
            state.tone_hz = cutoff_target;
            (false, cutoff_target, slope, false)
        } else {
            let span = tone_block.max(1) as f32;
            (
                false,
                state.tone_hz,
                (cutoff_target - state.tone_hz) / span,
                true,
            )
        }
    };
    let held_coeff = if tone_held && !tone_bypass {
        1.0 - unsafe { expf(-2.0 * core::f32::consts::PI * state.tone_hz / state.sample_rate) }
    } else {
        0.0
    };
    let gain_smooth = state.gain_smooth;
    // Rotate a unit oscillator: only four trig calls per block, none per sample.
    // Reconstruct from phase each block to avoid long-term recurrence drift.
    if trem_phase >= 0.0 {
        state.trem_phase = trem_phase;
    }
    let step = trem_hz / state.sample_rate as f64;
    let angle = core::f64::consts::TAU * state.trem_phase;
    let (mut oscillator_cos, mut oscillator_sin) = unsafe { (cos(angle), sin(angle)) };
    let (step_cos, step_sin) = unsafe {
        (
            cos(core::f64::consts::TAU * step),
            sin(core::f64::consts::TAU * step),
        )
    };
    // 2 ms gain smoothing softens depth/rate changes and playhead discontinuities.
    let trem_smoothing = 1.0 - unsafe { expf(-1.0 / (0.002 * state.sample_rate)) } as f64;
    let reverse_coefficients = unsafe {
        [
            1.0 - expf(-1.0 / (0.010 * state.sample_rate)),
            1.0 - expf(-1.0 / (0.005 * state.sample_rate)),
            1.0 - expf(-1.0 / (0.180 * state.sample_rate)),
            1.0 - expf(-core::f32::consts::TAU * 3500.0 / state.sample_rate),
        ]
    };
    // Even lengths make the two half-cycle windows exactly complementary.
    let reverse_length = ((reverse_seconds * state.sample_rate * 0.5) as usize).max(1) * 2;
    let reverse_fade = (0.020 * state.sample_rate).max(1.0) as usize;

    let mut input_channels = [core::ptr::null::<f32>(); 2];
    if !inputs.is_null() {
        for (channel, input) in input_channels.iter_mut().enumerate() {
            if channel < num_inputs.max(0) as usize {
                *input = unsafe { *inputs.add(channel) };
            }
        }
    }

    for frame in 0..frames.max(0) as usize {
        approach(&mut state.gain, target_gain, gain_smooth);
        approach(&mut state.mix, target_mix, gain_smooth);
        if !tone_held {
            if frame > 0 {
                tone_cursor += tone_step;
            }
            if tone_arrive && frame + 1 == tone_block as usize {
                tone_cursor = cutoff_target;
            }
            state.tone_hz = if tone_cursor < 10.0 {
                10.0
            } else if tone_cursor > 20_000.0 {
                20_000.0
            } else {
                tone_cursor
            };
        }
        if state.trem_after != trem_after {
            // Echo Level Off and Depth Off have nothing audible to discard, so
            // the order can change without the 10 ms mute. A sounding tremolo
            // or echo still fades out, clears the reverse history, and fades in.
            let echo_idle = state.reverse.level == 0.0;
            let trem_idle = trem_depth == 0.0 && (state.trem_gain - 1.0).abs() < 1.0e-6;
            if echo_idle && trem_idle {
                state.reverse.clear_history();
                state.trem_after = trem_after;
                state.routing_gain = 1.0;
            } else {
                state.routing_gain = (state.routing_gain - routing_step).max(0.0);
                if state.routing_gain == 0.0 {
                    state.reverse.clear_history();
                    state.trem_after = trem_after;
                }
            }
        } else {
            state.routing_gain = (state.routing_gain + routing_step).min(1.0);
        }

        // Read every input of this frame before writing any output (in place).
        let mut dry = [0.0f32; 2];
        for (channel, value) in dry.iter_mut().enumerate() {
            let input = input_channels[channel];
            if !input.is_null() {
                *value = unsafe { *input.add(frame) };
            }
        }

        let wah = state.wah.process(dry, target_sensitivity, target_sweep);
        let drive_on = drive > 0.0;
        let drive_blend = drive_blend * 0.01;
        let full_band = drive_lows != 0;
        // Keep the steady Clean clipper in this function, which is where it
        // was before the selector. A Lows change goes through the crossfade.
        let driven = if !full_band && state.drive.mix == 0.0 {
            state.drive.voices[0].process_split(wah, drive_targets, drive_blend, drive_on)
        } else if full_band && state.drive.mix == 1.0 {
            state.drive.voices[1].process_full(wah, drive_targets, drive_blend, drive_on)
        } else {
            state.drive.process(wah, drive_targets, drive_blend, drive_on, full_band)
        };
        let convolved = state.convolve(driven, &requested);
        let target_trem = 1.0 - trem_depth as f64 * 0.005 * (1.0 - oscillator_cos);
        state.trem_gain += trem_smoothing * (target_trem - state.trem_gain);
        if trem_depth == 0.0 && (1.0 - state.trem_gain).abs() < 1e-7 {
            state.trem_gain = 1.0; // Exact bypass after the fade, not a residual attenuation.
        }
        let next_cos = oscillator_cos * step_cos - oscillator_sin * step_sin;
        oscillator_sin = oscillator_sin * step_cos + oscillator_cos * step_sin;
        oscillator_cos = next_cos;
        let tone_coeff = if state.tone_hz >= 20_000.0 {
            0.0
        } else if tone_held {
            held_coeff
        } else {
            1.0 - unsafe { expf(-2.0 * core::f32::consts::PI * state.tone_hz / state.sample_rate) }
        };
        let tone_bypassed = state.tone_hz >= 20_000.0;
        let mut wet_frame = [0.0; 2];
        for (channel, value) in wet_frame.iter_mut().enumerate() {
            let wet = convolved[channel] * state.gain;
            let filtered = if tone_bypassed {
                // Track the input so leaving bypass does not step the one-pole.
                state.filters[channel] = wet;
                wet
            } else {
                state.filters[channel] = kill_denormal(
                    state.filters[channel] + tone_coeff * (wet - state.filters[channel]),
                );
                state.filters[channel]
            };
            *value = if state.trem_after {
                filtered
            } else {
                filtered * state.trem_gain as f32
            };
        }
        let wet_frame = state.reverse.process(
            wet_frame,
            dry,
            reverse_length,
            [
                reverse_level * 0.01,
                reverse_repeats * 0.0075,
                reverse_duck * 0.01,
            ],
            reverse_coefficients,
            reverse_fade,
        );
        for channel in 0..channels {
            let mut wet = wet_frame[channel];
            if state.trem_after {
                wet *= state.trem_gain as f32;
            }
            if state.routing_gain != 1.0 {
                wet *= state.routing_gain;
            }
            let dry = dry[channel];
            unsafe {
                *(*outputs.add(channel)).add(frame) = dry + (wet - dry) * state.mix;
            }
        }
    }
    state.trem_phase = (state.trem_phase + frames.max(0) as f64 * step) % 1.0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::boxed::Box;
    use std::vec;
    use std::vec::Vec;

    /// A prepared state plus the buffers the C++ shell would own.
    struct Harness {
        state: Box<MpcGuitarDsp>,
        _workspace: Vec<f32>,
        storage: Vec<Vec<f32>>,
        irs: Vec<MpcGuitarIr>,
        wah: (f32, f32),
        drive: (f32, f32),
        drive_lows: i32,
    }

    impl Harness {
        fn new(sr: f32, gain: f32, mix: f32, irs: &[Vec<f32>]) -> Self {
            let max = irs.iter().map(|ir| ir.len() as i32).max().unwrap_or(0);
            let mut workspace = vec![1.0f32; mpc_guitar_dsp_workspace_floats(max) as usize];
            let mut state: Box<core::mem::MaybeUninit<MpcGuitarDsp>> = Box::new_uninit();
            unsafe {
                mpc_guitar_dsp_prepare(
                    state.as_mut_ptr(),
                    sr,
                    workspace.as_mut_ptr(),
                    workspace.len() as i32,
                    gain,
                    mix,
                    50.0,
                    0.0,
                );
            }
            let mut storage = Vec::new();
            let mut prepared = Vec::new();
            for ir in irs {
                let mut buffer = vec![f32::NAN; mpc_guitar_ir_floats(ir.len() as i32) as usize];
                let mut desc = MpcGuitarIr::NONE;
                let ok = unsafe {
                    mpc_guitar_ir_prepare(
                        &mut desc,
                        buffer.as_mut_ptr(),
                        buffer.len() as i32,
                        ir.as_ptr(),
                        ir.len() as i32,
                        sr,
                    )
                };
                assert_eq!(ok, 1);
                storage.push(buffer);
                prepared.push(desc);
            }
            Self {
                state: unsafe { state.assume_init() },
                _workspace: workspace,
                storage,
                irs: prepared,
                wah: (50.0, 0.0),
                drive: (0.0, 100.0),
                drive_lows: 0,
            }
        }

        fn ir(&self, index: Option<usize>) -> *const MpcGuitarIr {
            index.map_or(core::ptr::null(), |i| &self.irs[i] as *const _)
        }

        /// In-place stereo processing in host blocks of the given sizes.
        fn process(
            &mut self,
            ir: Option<usize>,
            left: &mut [f32],
            right: &mut [f32],
            blocks: &[usize],
            params: (f32, f32, f32),
        ) {
            assert_eq!(self.storage.len(), self.irs.len());
            let ir = self.ir(ir);
            let mut start = 0;
            let mut b = 0;
            while start < left.len() {
                let n = blocks[b % blocks.len()].min(left.len() - start);
                let l = left[start..].as_mut_ptr();
                let r = right[start..].as_mut_ptr();
                let inputs = [l as *const f32, r as *const f32];
                let outputs = [l, r];
                unsafe {
                    mpc_guitar_dsp_process(
                        &mut *self.state,
                        ir,
                        inputs.as_ptr(),
                        outputs.as_ptr(),
                        2,
                        2,
                        n as i32,
                        params.0,
                        params.1,
                        params.2,
                        self.wah.0,
                        self.wah.1,
                        2.0,
                        0.0,
                        -1.0,
                        0.450,
                        0.0,
                        0.0,
                        0.0,
                        0,
                        self.drive.0,
                        self.drive.1,
                        0,
                        self.drive_lows,
                    );
                }
                start += n;
                b += 1;
            }
        }
    }

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
        }
        fn signal(&mut self, n: usize) -> Vec<f32> {
            (0..n).map(|_| self.next()).collect()
        }
    }

    /// Reference guitar-band power by direct DFT (independent of Goertzel).
    fn reference_band_power(ir: &[f64], sr: f64) -> f64 {
        let high = BAND_HIGH_HZ.min(0.45 * sr);
        (0..BAND_POINTS)
            .map(|i| {
                let hz =
                    BAND_LOW_HZ * (high / BAND_LOW_HZ).powf(i as f64 / (BAND_POINTS - 1) as f64);
                let w = 2.0 * std::f64::consts::PI * hz / sr;
                let (re, im) = ir.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, &h)| {
                    (re + h * (w * n as f64).cos(), im - h * (w * n as f64).sin())
                });
                re * re + im * im
            })
            .sum::<f64>()
            / BAND_POINTS as f64
    }

    /// The IR scaled to 0 dB average guitar-band gain, as prepare should.
    fn normalised(ir: &[f32], sr: f64) -> Vec<f64> {
        let h: Vec<f64> = ir.iter().map(|&s| s as f64).collect();
        let scale = 1.0 / reference_band_power(&h, sr).sqrt();
        h.iter().map(|&s| s * scale).collect()
    }

    fn direct_convolution(x: &[f32], h: &[f64]) -> Vec<f64> {
        (0..x.len())
            .map(|n| {
                (0..h.len().min(n + 1))
                    .map(|k| h[k] * x[n - k] as f64)
                    .sum()
            })
            .collect()
    }

    #[test]
    #[allow(clippy::needless_range_loop)]
    fn fft_matches_naive_dft_and_round_trips() {
        let fft = Fft::new();
        let mut rng = Lcg(7);
        let input: Vec<Complex> = (0..FFT_SIZE)
            .map(|_| Complex::new(rng.next(), rng.next()))
            .collect();
        let mut buf = [Complex::ZERO; FFT_SIZE];
        buf.copy_from_slice(&input);
        fft.forward(&mut buf);
        for k in 0..FFT_SIZE {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (n, x) in input.iter().enumerate() {
                let a = -2.0 * std::f64::consts::PI * (k * n) as f64 / FFT_SIZE as f64;
                re += x.re as f64 * a.cos() - x.im as f64 * a.sin();
                im += x.re as f64 * a.sin() + x.im as f64 * a.cos();
            }
            assert!(
                (buf[k].re as f64 - re).abs() < 1e-3 && (buf[k].im as f64 - im).abs() < 1e-3,
                "bin {k}"
            );
        }
        fft.inverse_unscaled(&mut buf);
        for (out, x) in buf.iter().zip(&input) {
            assert!((out.re / FFT_SIZE as f32 - x.re).abs() < 1e-5);
            assert!((out.im / FFT_SIZE as f32 - x.im).abs() < 1e-5);
        }
    }

    /// The core convolver equals direct-form convolution with the
    /// band-normalised IR, for IR lengths around every partition edge.
    #[test]
    fn convolution_matches_direct_form_with_zero_latency() {
        let mut rng = Lcg(42);
        // 8192 taps is many FFT partitions, so the tail is the spread
        // accumulator rather than a single boundary multiply.
        for length in [1, 5, 127, 128, 129, 255, 256, 257, 1000, 3001, 8192] {
            let ir = rng.signal(length);
            let mut h = Harness::new(48000.0, 0.0, 100.0, core::slice::from_ref(&ir));
            let left = rng.signal(2000);
            let right = rng.signal(2000);
            let expected_l = direct_convolution(&left, &normalised(&ir, 48000.0));
            let expected_r = direct_convolution(&right, &normalised(&ir, 48000.0));
            let requested = h.irs[0];
            for n in 0..left.len() {
                let out = h.state.convolve([left[n], right[n]], &requested);
                assert!(
                    (out[0] as f64 - expected_l[n]).abs() < 1e-4,
                    "len {length} left n {n}"
                );
                assert!(
                    (out[1] as f64 - expected_r[n]).abs() < 1e-4,
                    "len {length} right n {n}"
                );
            }
        }
    }

    #[test]
    fn process_is_independent_of_host_block_size() {
        let mut rng = Lcg(3);
        let ir = rng.signal(700);
        let left = rng.signal(3000);
        let right = rng.signal(3000);
        let mut reference: Option<(Vec<f32>, Vec<f32>)> = None;
        for blocks in [&[512][..], &[1], &[7, 127, 32], &[128]] {
            let mut h = Harness::new(44100.0, 3.0, 60.0, core::slice::from_ref(&ir));
            let (mut l, mut r) = (left.clone(), right.clone());
            h.process(Some(0), &mut l, &mut r, blocks, (3.0, 5000.0, 60.0));
            assert!(l.iter().chain(&r).all(|v| v.is_finite()));
            match &reference {
                None => reference = Some((l, r)),
                Some((rl, rr)) => {
                    assert_eq!(&l, rl);
                    assert_eq!(&r, rr);
                }
            }
        }
    }

    /// After a switch and its crossfade the output is exactly the new IR's
    /// convolution of the whole input history; during the fade it stays
    /// between the two.
    #[test]
    fn switching_ir_crossfades_then_matches_new_ir_exactly() {
        let mut rng = Lcg(11);
        let a = rng.signal(400);
        let b = rng.signal(1500);
        let mut h = Harness::new(48000.0, 0.0, 100.0, &[a.clone(), b.clone()]);
        let x = rng.signal(4000);
        let ya = direct_convolution(&x, &normalised(&a, 48000.0));
        let yb = direct_convolution(&x, &normalised(&b, 48000.0));
        let (ia, ib) = (h.irs[0], h.irs[1]);
        let switch_at: usize = 1000; // mid-partition; latches at 1024
        let latch = switch_at.next_multiple_of(PARTITION);
        for n in 0..x.len() {
            let requested = if n < switch_at { &ia } else { &ib };
            let out = h.state.convolve([x[n], 0.0], requested)[0] as f64;
            if n < latch {
                assert!((out - ya[n]).abs() < 1e-4, "n {n}");
            } else if n >= latch + FADE_SAMPLES as usize {
                assert!((out - yb[n]).abs() < 1e-4, "n {n}");
            } else {
                let (lo, hi) = (ya[n].min(yb[n]) - 1e-4, ya[n].max(yb[n]) + 1e-4);
                assert!(out >= lo && out <= hi, "n {n} during fade");
            }
        }
    }

    #[test]
    fn flat_ir_is_normalised_to_unity_and_direct_is_identity() {
        // A delayed impulse of gain 2 is flat: it is scaled to exactly 1.
        let ir = vec![0.0, 2.0];
        let mut h = Harness::new(48000.0, 0.0, 100.0, &[ir]);
        let head = h.irs[0].head();
        assert!((head[PARTITION - 2] - 1.0).abs() < 1e-6);
        assert!(
            head.iter()
                .enumerate()
                .all(|(i, &t)| i == PARTITION - 2 || t == 0.0)
        );
        assert_eq!(h.irs[0].partitions, 0);
        let direct = dirac();
        for n in 0..300 {
            let x = [n as f32 * 0.001, -(n as f32) * 0.002];
            assert_eq!(h.state.convolve(x, &direct), x);
        }
        // Too-small storage is refused.
        let mut desc = MpcGuitarIr::NONE;
        let mut tiny = [0.0f32; 4];
        let samples = [1.0f32; 300];
        assert_eq!(
            unsafe {
                mpc_guitar_ir_prepare(
                    &mut desc,
                    tiny.as_mut_ptr(),
                    4,
                    samples.as_ptr(),
                    300,
                    48000.0,
                )
            },
            0
        );
    }

    /// A resonant, cabinet-like IR comes out at 0 dB average gain over the
    /// guitar band at any level and rate, where unit energy would be loud.
    #[test]
    fn resonant_ir_plays_at_unity_guitar_band_gain() {
        for sr in [44100.0f32, 48000.0, 96000.0] {
            for level in [0.01f32, 1.0, 30.0] {
                // Two decaying resonances (~110 Hz and ~2.5 kHz), 2000 samples.
                let ir: Vec<f32> = (0..2000)
                    .map(|n| {
                        let t = n as f32 / sr;
                        level
                            * ((-t * 60.0).exp() * (2.0 * std::f32::consts::PI * 110.0 * t).sin()
                                + 0.7
                                    * (-t * 400.0).exp()
                                    * (2.0 * std::f32::consts::PI * 2500.0 * t).sin())
                    })
                    .collect();
                let mut h = Harness::new(sr, 0.0, 100.0, core::slice::from_ref(&ir));
                // The convolver's impulse response is the prepared IR.
                let requested = h.irs[0];
                let response: Vec<f64> = (0..2000)
                    .map(|n| {
                        h.state
                            .convolve([if n == 0 { 1.0 } else { 0.0 }, 0.0], &requested)[0]
                            as f64
                    })
                    .collect();
                let gain_db = 10.0 * reference_band_power(&response, sr as f64).log10();
                assert!(gain_db.abs() < 0.01, "{sr} Hz, level {level}: {gain_db} dB");
                // Unit-energy scaling would have made this IR clearly louder.
                let energy: f64 = ir.iter().map(|&s| (s as f64).powi(2)).sum();
                let unit: Vec<f64> = ir.iter().map(|&s| s as f64 / energy.sqrt()).collect();
                assert!(10.0 * reference_band_power(&unit, sr as f64).log10() > 3.0);
            }
        }
    }

    #[test]
    fn resampling_preserves_waveform_shape_and_length() {
        assert_eq!(
            mpc_guitar_ir_resampled_frames(48000, 48000.0, 44100.0),
            44100
        );
        assert_eq!(mpc_guitar_ir_resampled_frames(1000, 44100.0, 48000.0), 1089);
        assert_eq!(mpc_guitar_ir_resampled_frames(1000, 48000.0, 48000.0), 1000);
        for (src_rate, dst_rate) in [
            (48000.0f32, 44100.0f32),
            (44100.0, 96000.0),
            (96000.0, 44100.0),
        ] {
            // A 1 kHz sine, well inside both bands, keeps its shape at the new rate.
            let src: Vec<f32> = (0..4000)
                .map(|n| {
                    (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / src_rate as f64).sin() as f32
                })
                .collect();
            let frames = mpc_guitar_ir_resampled_frames(src.len() as i32, src_rate, dst_rate);
            let mut dst = vec![0.0f32; frames as usize];
            unsafe {
                mpc_guitar_ir_resample(
                    src.as_ptr(),
                    src.len() as i32,
                    src_rate,
                    dst.as_mut_ptr(),
                    frames,
                    dst_rate,
                );
            }
            // Skip the filter's edge regions.
            let margin = 200;
            for (n, &y) in dst
                .iter()
                .enumerate()
                .take(frames as usize - margin)
                .skip(margin)
            {
                let expected =
                    (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / dst_rate as f64).sin();
                assert!(
                    (y as f64 - expected).abs() < 2e-3,
                    "{src_rate}->{dst_rate} n {n}: {y} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn dry_audio_is_unchanged_in_place_with_distinct_stereo_inputs() {
        for sr in [44100.0, 48000.0, 96000.0] {
            for frames in [32, 127, 512] {
                let mut h = Harness::new(sr, 24.0, 0.0, &[vec![0.3; 900]]);
                h.wah = (100.0, 100.0);
                let mut left = [0.125; 512];
                let mut right = [-0.3; 512];
                h.process(
                    Some(0),
                    &mut left[..frames],
                    &mut right[..frames],
                    &[frames],
                    (24.0, 100.0, 0.0),
                );
                assert_eq!(left, [0.125; 512]);
                assert_eq!(right, [-0.3; 512]);
            }
        }
    }

    #[test]
    fn wet_filter_impulse_matches_analytic_response_without_stereo_leakage() {
        for sr in [44100.0_f32, 96000.0] {
            let mut h = Harness::new(sr, 0.0, 100.0, &[]);
            let mut left = [0.0; 127];
            left[0] = 0.75;
            let mut right = [0.0; 127];
            h.process(None, &mut left, &mut right, &[127], (0.0, 1700.0, 100.0));
            let decay = (-2.0 * std::f64::consts::PI * 1700.0 / sr as f64).exp();
            for (n, actual) in left.iter().enumerate() {
                let expected = 0.75 * (1.0 - decay) * decay.powi(n as i32);
                assert!((*actual as f64 - expected).abs() < 1e-6);
            }
            assert_eq!(right, [0.0; 127]);
        }
    }

    #[test]
    fn gain_and_partial_mix_have_expected_levels_and_reset_clears_history() {
        let mut h = Harness::new(48000.0, -6.0206, 25.0, &[vec![0.5; 1000]]);
        let mut left = [0.125; 512];
        let mut right = [-0.3; 512];
        h.process(None, &mut left, &mut right, &[512], (-6.0206, 2500.0, 25.0));
        // -6.0206 dB is half amplitude; 75% dry + 25% half-gain = 0.875.
        assert!((left[511] - 0.125 * 0.875).abs() < 1e-6);
        assert!((right[511] + 0.3 * 0.875).abs() < 1e-6);

        // Fill the long IR's history, then reset: silence in gives silence out.
        let mut noise = Lcg(5).signal(2048);
        let mut noise_r = noise.clone();
        h.process(
            Some(0),
            &mut noise,
            &mut noise_r,
            &[256],
            (0.0, 2500.0, 100.0),
        );
        unsafe { mpc_guitar_dsp_reset(&mut *h.state, 0.0, 100.0, 50.0, 0.0) };
        let mut silent_l = [0.0; 2048];
        let mut silent_r = [0.0; 2048];
        h.process(
            Some(0),
            &mut silent_l,
            &mut silent_r,
            &[512],
            (0.0, 2500.0, 100.0),
        );
        assert_eq!(silent_l, [0.0; 2048]);
        assert_eq!(silent_r, [0.0; 2048]);
    }

    #[test]
    fn wah_opens_with_input_sensitivity_and_sweep_without_boosting_dc() {
        // A tiny 8 kHz probe on a positive DC level separates detector level
        // from measured audio gain. Well above 3 kHz, opening the low-pass
        // always increases the probe; resonance cannot reverse the comparison.
        let gain = |level: f32, sensitivity: f32, sweep: f32| {
            let mut h = Harness::new(44100.0, 0.0, 100.0, &[]);
            h.wah = (sensitivity, sweep);
            let mut left: Vec<f32> = (0..44100)
                .map(|n| {
                    level
                        + 0.001 * (2.0 * core::f32::consts::PI * 8000.0 * n as f32 / 44100.0).sin()
                })
                .collect();
            let mut right = vec![0.0; left.len()];
            h.process(
                None,
                &mut left,
                &mut right,
                &[32, 127, 512],
                (0.0, 20000.0, 100.0),
            );
            assert!(
                right.iter().all(|&x| x == 0.0),
                "wah must not leak stereo audio"
            );
            let tail = &left[39690..];
            let mean = tail.iter().sum::<f32>() / tail.len() as f32;
            assert!(
                (mean - level).abs() < 1.0e-4,
                "Sensitivity is not audio gain"
            );
            (tail.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / tail.len() as f32).sqrt()
        };
        let soft = gain(0.03, 50.0, 100.0);
        let hard = gain(0.20, 50.0, 100.0);
        assert!(
            hard > soft * 4.0,
            "hard picking must open the filter: {soft} -> {hard}"
        );
        assert!(gain(0.10, 80.0, 100.0) > gain(0.10, 10.0, 100.0) * 4.0);
        assert!(gain(0.20, 50.0, 100.0) > gain(0.20, 50.0, 40.0) * 4.0);
        assert!(
            gain(0.20, 50.0, 0.0) > hard,
            "Off must remove the closed filter"
        );
    }

    #[test]
    fn wah_sweep_reserves_pronounced_movement_for_the_upper_quarter() {
        // Above the entire sweep range, probe gain rises monotonically with
        // cutoff. A strong DC pedestal fixes the envelope so this measures
        // Sweep's audible effect, independently of picking and resonance peaks.
        let gain = |sweep: f32| {
            let mut h = Harness::new(44100.0, 0.0, 100.0, &[]);
            h.wah = (50.0, sweep);
            let mut left: Vec<f32> = (0..44100)
                .map(|n| {
                    0.20 + 0.001 * (2.0 * core::f32::consts::PI * 8000.0 * n as f32 / 44100.0).sin()
                })
                .collect();
            let mut right = vec![0.0; left.len()];
            h.process(None, &mut left, &mut right, &[128], (0.0, 20000.0, 100.0));
            let tail = &left[35280..];
            let mean = tail.iter().map(|x| *x as f64).sum::<f64>() / tail.len() as f64;
            assert!((mean - 0.20).abs() < 1.0e-4);
            let power =
                tail.iter().map(|x| (*x as f64 - mean).powi(2)).sum::<f64>() / tail.len() as f64;
            (2.0 * power).sqrt() / 0.001
        };
        let response = [25.0, 50.0, 75.0, 87.5, 100.0].map(gain);
        assert!(response.windows(2).all(|pair| pair[1] > pair[0]));
        let lower_quarter = response[1] / response[0];
        let middle_quarter = response[2] / response[1];
        let upper_quarter = response[4] / response[2];
        assert!(
            upper_quarter > 4.0 && upper_quarter > middle_quarter * 1.3,
            "75–100 must retain substantial travel, not flatten out: {response:?}"
        );
        assert!(middle_quarter > lower_quarter);
    }

    #[test]
    fn wah_links_right_hand_attacks_and_does_not_cancel_antiphase_inputs() {
        let render = |right_level: f32, antiphase: bool| {
            let mut h = Harness::new(48000.0, 0.0, 100.0, &[]);
            h.wah = (75.0, 100.0);
            let mut left: Vec<f32> = (0..24000)
                .map(|n| 0.01 * (2.0 * core::f32::consts::PI * 6000.0 * n as f32 / 48000.0).sin())
                .collect();
            let mut right = if antiphase {
                left.iter().map(|x| -x).collect()
            } else {
                vec![right_level; left.len()]
            };
            h.process(None, &mut left, &mut right, &[96], (0.0, 20000.0, 100.0));
            (left, right)
        };
        let (quiet, silent) = render(0.0, false);
        let (linked, _) = render(0.5, false);
        assert!(silent.iter().all(|&x| x == 0.0));
        let power = |x: &[f32]| x[12000..].iter().map(|v| v * v).sum::<f32>();
        assert!(
            power(&linked) > power(&quiet) * 16.0,
            "right channel must open left filter"
        );
        let (anti_l, anti_r) = render(0.0, true);
        assert_eq!(
            anti_l, quiet,
            "opposite polarities must not cancel the envelope"
        );
        for (l, r) in anti_l.iter().zip(anti_r) {
            assert_eq!(*l, -r);
        }
    }

    #[test]
    fn wah_automation_is_block_independent_and_returns_to_exact_bypass() {
        let input = Lcg(93).signal(24000);
        let render = |blocks: &[usize]| {
            let mut h = Harness::new(44100.0, 0.0, 100.0, &[]);
            let mut left = input.clone();
            let mut right: Vec<f32> = input.iter().map(|x| x * -0.37).collect();
            for (range, wah) in [
                (0..8000, (90.0, 100.0)),
                (8000..16000, (10.0, 2.0)),
                (16000..24000, (50.0, 0.0)),
            ] {
                h.wah = wah;
                h.process(
                    None,
                    &mut left[range.clone()],
                    &mut right[range],
                    blocks,
                    (0.0, 20000.0, 100.0),
                );
            }
            assert!(
                left.iter()
                    .chain(&right)
                    .all(|x| x.is_finite() && x.abs() < 5.0)
            );
            (left, right)
        };
        assert_eq!(render(&[1]), render(&[512, 32, 127]));
        let (active, _) = render(&[128]);
        let mut h = Harness::new(44100.0, 0.0, 100.0, &[]);
        let mut bypass = input.clone();
        let mut right = input.clone();
        h.process(None, &mut bypass, &mut right, &[128], (0.0, 20000.0, 100.0));
        assert_eq!(&active[23000..], &bypass[23000..]);
        assert_ne!(&active[4000..8000], &bypass[4000..8000]);
    }

    #[test]
    fn drive_clips_only_the_upper_band_and_off_returns_to_exact_bypass() {
        // Harmonic residual after removing the best-fit sine at the input
        // frequency, relative to that sine. 2205 samples hold whole cycles of
        // both test tones at 44.1 kHz. A full-band drive fails the low tone;
        // driving the wrong band fails the high tone.
        let distortion = |hz: f32, drive: (f32, f32)| {
            let mut h = Harness::new(44100.0, 0.0, 100.0, &[]);
            h.drive = drive;
            let tone = |n: usize| 0.3 * (core::f32::consts::TAU * hz * n as f32 / 44100.0).sin();
            let mut left: Vec<f32> = (0..22050).map(tone).collect();
            let mut right: Vec<f32> = left.iter().map(|x| -x).collect();
            h.process(None, &mut left, &mut right, &[127], (0.0, 20000.0, 100.0));
            assert!(left.iter().zip(&right).all(|(l, r)| (l + r).abs() < 1e-6));
            let y = &left[22050 - 2205..];
            let w = |n: usize| core::f32::consts::TAU * hz * (n + 22050 - 2205) as f32 / 44100.0;
            let a = y
                .iter()
                .enumerate()
                .map(|(n, v)| v * w(n).sin())
                .sum::<f32>()
                * 2.0
                / 2205.0;
            let b = y
                .iter()
                .enumerate()
                .map(|(n, v)| v * w(n).cos())
                .sum::<f32>()
                * 2.0
                / 2205.0;
            let residual = y
                .iter()
                .enumerate()
                .map(|(n, v)| (v - a * w(n).sin() - b * w(n).cos()).powi(2))
                .sum::<f32>()
                / 2205.0;
            (residual / ((a * a + b * b) / 2.0)).sqrt()
        };
        let low = distortion(80.0, (100.0, 100.0));
        let high = distortion(1600.0, (100.0, 100.0));
        assert!(low < 0.03, "lows must stay clean at full drive: {low}");
        assert!(high > 0.2, "highs must be clipped at full drive: {high}");
        assert!(
            distortion(1600.0, (100.0, 0.0)) < 0.002,
            "Blend 0 must not clip"
        );
        assert!(distortion(1600.0, (100.0, 50.0)) < high);

        let input = Lcg(41).signal(24000);
        let mut h = Harness::new(44100.0, 0.0, 100.0, &[]);
        let mut left = input.clone();
        let mut right = input.clone();
        h.drive = (80.0, 100.0);
        h.process(
            None,
            &mut left[..12000],
            &mut right[..12000],
            &[64],
            (0.0, 20000.0, 100.0),
        );
        h.drive = (0.0, 100.0);
        h.process(
            None,
            &mut left[12000..],
            &mut right[12000..],
            &[64],
            (0.0, 20000.0, 100.0),
        );
        let mut bypass = input.clone();
        let mut bypass_r = input;
        Harness::new(44100.0, 0.0, 100.0, &[]).process(
            None,
            &mut bypass,
            &mut bypass_r,
            &[64],
            (0.0, 20000.0, 100.0),
        );
        assert_ne!(&left[4000..12000], &bypass[4000..12000]);
        assert_eq!(&left[23000..], &bypass[23000..]);
    }

    #[test]
    fn tone_maximum_is_a_wire_and_lower_tones_keep_the_one_pole() {
        for sr in [44100.0_f32, 48000.0, 96000.0] {
            let mut wire = Harness::new(sr, 0.0, 100.0, &[]);
            let input: Vec<f32> = (0..1024).map(|n| (n as f32 * 0.01).sin() * 0.5).collect();
            let mut left = input.clone();
            let mut right = input.clone();
            wire.process(
                None,
                &mut left,
                &mut right,
                &[64, 128],
                (0.0, 20000.0, 100.0),
            );
            assert_eq!(left, input, "{sr} Hz Tone 100 must not filter");
            assert_eq!(right, input);
        }
        // Warm (2.5 kHz) and Dark (800 Hz) stay on the original one-pole.
        for cutoff in [800.0_f32, 2500.0] {
            let sr = 48000.0_f32;
            let mut h = Harness::new(sr, 0.0, 100.0, &[]);
            let mut left = [0.0; 127];
            left[0] = 0.75;
            let mut right = [0.0; 127];
            h.process(None, &mut left, &mut right, &[127], (0.0, cutoff, 100.0));
            let decay = (-2.0 * std::f64::consts::PI * f64::from(cutoff) / f64::from(sr)).exp();
            for (n, actual) in left.iter().enumerate() {
                let expected = 0.75 * (1.0 - decay) * decay.powi(n as i32);
                assert!(
                    (*actual as f64 - expected).abs() < 1e-6,
                    "{cutoff} Hz sample {n}"
                );
            }
        }
    }

    #[test]
    fn gain_and_mix_settle_in_about_10ms_at_every_rate() {
        for sr in [44100.0_f32, 96000.0] {
            let mut h = Harness::new(sr, -24.0, 100.0, &[]);
            let settle = (0.05 * sr) as usize;
            let mut quiet = vec![0.25_f32; settle];
            let mut quiet_r = quiet.clone();
            h.process(
                None,
                &mut quiet,
                &mut quiet_r,
                &[128],
                (-24.0, 20000.0, 100.0),
            );
            let rise_n = (0.05 * sr) as usize;
            let mut rise = vec![0.25_f32; rise_n];
            let mut rise_r = rise.clone();
            h.process(None, &mut rise, &mut rise_r, &[128], (24.0, 20000.0, 100.0));
            let g0 = 10f64.powf(-24.0 / 20.0);
            let g1 = 10f64.powf(24.0 / 20.0);
            let level = 0.25 * (g0 + (1.0 - 1.0 / std::f64::consts::E) * (g1 - g0));
            let sample = rise
                .iter()
                .position(|value| f64::from(*value) >= level)
                .expect("gain never reached 63%");
            let ms = sample as f64 / f64::from(sr) * 1_000.0;
            assert!(
                (ms - 10.0).abs() < 0.5,
                "{sr} Hz gain smoother reached 63% at {ms} ms"
            );
        }
    }

    #[test]
    fn decaying_tone_does_not_leave_subnormals() {
        let mut h = Harness::new(48000.0, 0.0, 100.0, &[]);
        let mut left = vec![0.0_f32; 48_000];
        left[0] = 1.0;
        let mut right = vec![0.0; left.len()];
        h.process(None, &mut left, &mut right, &[128], (0.0, 100.0, 100.0));
        assert!(
            left[40_000..].iter().all(|sample| !sample.is_subnormal()),
            "tone tail must not sit on subnormals"
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn audio_callback_enables_ftz_and_daz() {
        let mut h = Harness::new(48000.0, 0.0, 100.0, &[]);
        let mut left = [0.0_f32; 32];
        let mut right = [0.0; 32];
        h.process(None, &mut left, &mut right, &[32], (0.0, 20000.0, 100.0));
        let mut mxcsr: u32 = 0;
        unsafe {
            core::arch::asm!(
                "stmxcsr [{ptr}]",
                ptr = in(reg) &mut mxcsr,
                options(nostack, preserves_flags)
            );
        }
        assert_eq!(mxcsr & 0x8040, 0x8040, "mxcsr {mxcsr:#x} missing FTZ/DAZ");
    }

    #[test]
    fn drive_removes_clipper_dc_and_keeps_exact_bypass() {
        let sr = 48_000.0_f32;
        let mut h = Harness::new(sr, 0.0, 100.0, &[]);
        h.drive = (100.0, 100.0);
        let mut left: Vec<f32> = (0..sr as usize)
            .map(|i| {
                let w = 2.0 * std::f64::consts::PI * 400.0 * i as f64 / f64::from(sr);
                (0.30 * w.sin() + 0.12 * (2.0 * w).sin()) as f32
            })
            .collect();
        let mut right = left.clone();
        h.process(None, &mut left, &mut right, &[128], (0.0, 20_000.0, 100.0));
        // 400 Hz at 48 kHz is 120 samples/cycle. An integer cycle count so the
        // mean is the real DC, not a leftover fraction of the waveform.
        let tail = &left[left.len() - 120 * 80..];
        let mean = tail.iter().map(|v| f64::from(*v)).sum::<f64>() / tail.len() as f64;
        let rms =
            (tail.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / tail.len() as f64).sqrt();
        assert!(
            mean.abs() / rms < 1.0e-3,
            "clipper DC is {:.1} dB under the signal",
            20.0 * (mean.abs() / rms).log10()
        );
    }

    #[test]
    fn idle_trem_position_does_not_mute_but_a_live_echo_still_fades() {
        let sr = 48_000.0_f32;
        let n = sr as usize;
        let half = n / 2;
        let run = |level: f32, prepare_echo: bool| {
            let mut h = Harness::new(sr, 0.0, 100.0, &[]);
            let mut ring = vec![0.0_f32; (4.0 * sr) as usize * 2 + 8];
            if prepare_echo {
                unsafe {
                    mpc_guitar_reverse_prepare(
                        &mut *h.state,
                        ring.as_mut_ptr(),
                        (ring.len() / 2) as i32,
                    );
                }
            }
            let mut left = vec![0.5_f32; n];
            let mut right = vec![0.5_f32; n];
            for (range, trem_after) in [(0..half, 0), (half..n, 1)] {
                let l = left[range.clone()].as_mut_ptr();
                let r = right[range.clone()].as_mut_ptr();
                let inputs = [l as *const f32, r as *const f32];
                let outputs = [l, r];
                unsafe {
                    mpc_guitar_dsp_process(
                        &mut *h.state,
                        core::ptr::null(),
                        inputs.as_ptr(),
                        outputs.as_ptr(),
                        2,
                        2,
                        (range.end - range.start) as i32,
                        0.0,
                        20_000.0,
                        100.0,
                        50.0,
                        0.0,
                        2.0,
                        0.0,
                        -1.0,
                        0.45,
                        35.0,
                        0.0,
                        level,
                        trem_after,
                        0.0,
                        100.0,
                        0,
                        0,
                    );
                }
            }
            let _ = ring;
            left[half - 2_000..half + 8_000]
                .iter()
                .copied()
                .fold(f32::MAX, f32::min)
        };
        let idle = run(0.0, false);
        assert!(idle > 0.45, "idle order change dipped to {idle}");
        let live = run(80.0, true);
        assert!(live < 0.05, "a sounding echo should still mute, min {live}");
    }

    #[test]
    fn soft_clean_vector_checksum() {
        let sr = 48_000.0_f32;
        let mut h = Harness::new(sr, 0.0, 100.0, &[]);
        h.drive = (73.0, 40.0);
        let n = 4096;
        let mut left: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / sr;
                0.22 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                    + 0.07 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
            })
            .collect();
        let mut right = left.clone();
        h.process(None, &mut left, &mut right, &[128], (0.0, 20_000.0, 100.0));
        let sum = left
            .iter()
            .chain(&right)
            .fold(0u64, |acc, sample| acc.wrapping_add(sample.to_bits() as u64));
        assert_eq!(sum, 17_204_412_224_812, "Soft+Clean drifted from main");
    }

    #[test]
    fn drive_off_swaps_lows_without_leaving_the_input() {
        let sr = 48_000.0_f32;
        let n = 2048;
        let mut h = Harness::new(sr, 0.0, 100.0, &[]);
        h.drive = (0.0, 100.0);
        let mut left: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
        let mut right = left.clone();
        let input = left.clone();
        h.process(
            None,
            &mut left[..512],
            &mut right[..512],
            &[128],
            (0.0, 20_000.0, 100.0),
        );
        h.drive_lows = 1;
        h.process(
            None,
            &mut left[512..],
            &mut right[512..],
            &[64],
            (0.0, 20_000.0, 100.0),
        );
        assert_eq!(left, input);
        assert_eq!(right, input);
    }

    #[test]
    fn lows_crossfade_step_stays_near_the_engage_fade() {
        let sr = 48_000.0_f32;
        let n = (0.20 * sr) as usize;
        let sine = |i: usize| 0.25 * (core::f32::consts::TAU * 1000.0 * i as f32 / sr).sin();
        let max_step = |samples: &[f32]| {
            samples
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .fold(0.0_f32, f32::max)
        };
        let mut engage = Harness::new(sr, 0.0, 100.0, &[]);
        let mut left: Vec<f32> = (0..n).map(sine).collect();
        let mut right = left.clone();
        engage.drive = (0.0, 100.0);
        engage.process(
            None,
            &mut left[..n / 2],
            &mut right[..n / 2],
            &[128],
            (0.0, 20_000.0, 100.0),
        );
        engage.drive = (100.0, 100.0);
        engage.process(
            None,
            &mut left[n / 2..],
            &mut right[n / 2..],
            &[128],
            (0.0, 20_000.0, 100.0),
        );
        let engage_step = max_step(&left[n / 2 - 64..n / 2 + (0.02 * sr) as usize]);

        let mut switched = Harness::new(sr, 0.0, 100.0, &[]);
        let mut left: Vec<f32> = (0..n).map(sine).collect();
        let mut right = left.clone();
        switched.drive = (100.0, 100.0);
        switched.process(
            None,
            &mut left[..n / 2],
            &mut right[..n / 2],
            &[128],
            (0.0, 20_000.0, 100.0),
        );
        switched.drive_lows = 1;
        switched.process(
            None,
            &mut left[n / 2..],
            &mut right[n / 2..],
            &[128],
            (0.0, 20_000.0, 100.0),
        );
        let switch_step = max_step(&left[n / 2 - 64..n / 2 + (0.02 * sr) as usize]);
        assert!(
            switch_step <= engage_step * 2.0 + 1.0e-4,
            "Lows step {switch_step} exceeds engage step {engage_step} by more than 6 dB"
        );
        assert!(left.iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn driven_soft_clips_the_low_band_and_settles_on_the_full_band_voice() {
        let sr = 48_000.0_f32;
        let distortion = |hz: f32, lows: i32| {
            let mut h = Harness::new(sr, 0.0, 100.0, &[]);
            h.drive = (100.0, 100.0);
            h.drive_lows = lows;
            let mut left: Vec<f32> = (0..24_000)
                .map(|i| 0.3 * (core::f32::consts::TAU * hz * i as f32 / sr).sin())
                .collect();
            let mut right = left.clone();
            h.process(None, &mut left, &mut right, &[128], (0.0, 20_000.0, 100.0));
            // Four exact cycles so spectral leakage is not counted as distortion.
            let cycle = (sr / hz) as usize;
            let y = &left[left.len() - 4 * cycle..];
            let origin = left.len() - 4 * cycle;
            let w = |n: usize| core::f32::consts::TAU * hz * (n + origin) as f32 / sr;
            let m = y.len() as f32;
            let a = y.iter().enumerate().map(|(n, v)| v * w(n).sin()).sum::<f32>() * 2.0 / m;
            let b = y.iter().enumerate().map(|(n, v)| v * w(n).cos()).sum::<f32>() * 2.0 / m;
            let residual = y
                .iter()
                .enumerate()
                .map(|(n, v)| (v - a * w(n).sin() - b * w(n).cos()).powi(2))
                .sum::<f32>()
                / m;
            (residual / ((a * a + b * b) / 2.0)).sqrt()
        };
        let clean_low = distortion(80.0, 0);
        let driven_low = distortion(80.0, 1);
        assert!(clean_low < 0.03, "Clean lows must stay clean: {clean_low}");
        assert!(driven_low > 0.2, "Driven lows must clip: {driven_low}");

        let n = 12_000;
        let sine = |i: usize| 0.25 * (core::f32::consts::TAU * 1000.0 * i as f32 / sr).sin();
        let mut steady = Harness::new(sr, 0.0, 100.0, &[]);
        steady.drive = (80.0, 100.0);
        steady.drive_lows = 1;
        let mut steady_l: Vec<f32> = (0..n).map(sine).collect();
        let mut steady_r = steady_l.clone();
        steady.process(
            None,
            &mut steady_l,
            &mut steady_r,
            &[128],
            (0.0, 20_000.0, 100.0),
        );

        let mut faded = Harness::new(sr, 0.0, 100.0, &[]);
        faded.drive = (80.0, 100.0);
        let mut faded_l: Vec<f32> = (0..n).map(sine).collect();
        let mut faded_r = faded_l.clone();
        faded.process(
            None,
            &mut faded_l[..4000],
            &mut faded_r[..4000],
            &[128],
            (0.0, 20_000.0, 100.0),
        );
        faded.drive_lows = 1;
        faded.process(
            None,
            &mut faded_l[4000..],
            &mut faded_r[4000..],
            &[128],
            (0.0, 20_000.0, 100.0),
        );
        let err = faded_l[10_000..]
            .iter()
            .zip(&steady_l[10_000..])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            err < 1.0e-3,
            "settled Driven voice differs from a voice that was Driven throughout: {err}"
        );
    }

    #[test]
    fn state_fits_the_shells_storage() {
        assert!(mpc_guitar_dsp_state_bytes() as usize <= STATE_BYTES);
        assert_eq!(mpc_guitar_dsp_workspace_floats(PARTITION as i32), 0);
        assert_eq!(
            mpc_guitar_dsp_workspace_floats(PARTITION as i32 + 1),
            (2 * FFT_SIZE) as i32
        );
        assert_eq!(mpc_guitar_ir_floats(0), PARTITION as i32);
    }
}
