//! MPC Guitar audio processing: wet gain -> one-pole low-pass -> dry/wet mix.
//! The SDK shell owns the state and buffers. Processing allocates nothing.
#![no_std]

#[cfg(test)]
extern crate std;

// Use the same C math library as the original C++ DSP. No Rust dependencies,
// allocator, or std runtime are linked into the plugin.
#[cfg_attr(unix, link(name = "m"))]
unsafe extern "C" {
    fn expf(value: f32) -> f32;
    fn powf(base: f32, exponent: f32) -> f32;
    #[cfg(not(test))]
    fn abort() -> !;
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    // Never unwind across C++. A panic is a programming error, not DSP control
    // flow; all normal callback operations below are allocation/panic-free.
    unsafe { abort() }
}

// Precompiled core can retain an exception-personality reference in debug
// builds even with panic=abort. This library never unwinds; if an unwinder
// nevertheless enters it, terminate rather than unwinding through the C ABI.
#[cfg(not(test))]
#[unsafe(no_mangle)]
pub extern "C" fn rust_eh_personality() -> ! {
    unsafe { abort() }
}

/// C-compatible storage; keep the layout identical to src/mpc_guitar_dsp.h.
/// Only Rust interprets the contents; C++ supplies one instance per plugin.
#[repr(C)]
pub struct MpcGuitarDsp {
    sample_rate: f32,
    filters: [f32; 2],
    gain: f32,
    mix: f32,
}

fn db_to_gain(db: f32) -> f32 {
    unsafe { powf(10.0, db / 20.0) }
}

/// Set the sample rate and clear audio history before playback starts.
///
/// # Safety
/// `state` must point to exclusively owned, aligned, writable state storage.
/// `sample_rate` must be a valid positive host audio sample rate.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_dsp_prepare(
    state: *mut MpcGuitarDsp,
    sample_rate: f32,
    gain_db: f32,
    mix_percent: f32,
) {
    // Write the whole value before creating a reference: the shell's storage
    // does not need to have been initialized by Rust yet.
    unsafe {
        state.write(MpcGuitarDsp {
            sample_rate,
            filters: [0.0; 2],
            gain: db_to_gain(gain_db),
            mix: mix_percent * 0.01,
        });
    }
}

/// Clear filter history and snap smoothers to the current parameter values.
///
/// # Safety
/// `state` must be exclusively owned, initialized storage. Zero-initialized
/// shell storage is valid here, but prepare must run before audio processing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_dsp_reset(
    state: *mut MpcGuitarDsp,
    gain_db: f32,
    mix_percent: f32,
) {
    let state = unsafe { &mut *state };
    state.filters = [0.0; 2];
    state.gain = db_to_gain(gain_db);
    state.mix = mix_percent * 0.01;
}

/// Process planar audio, including input/output buffers that alias in place.
/// Missing input channels are silence. At most two output channels are used.
///
/// # Safety
/// `state` must be exclusively owned, initialized state, separate from buffers.
/// `outputs` must contain `min(num_outputs, 2)` valid writable channel pointers
/// with `frames` samples each. Inputs may be null; otherwise the pointer array
/// must contain `num_inputs` entries, each null or readable for `frames` samples.
/// Channels must be disjoint except for corresponding input/output aliasing.
/// Counts must be nonnegative; parameters must be finite and in manifest range.
/// The SDK shell guarantees these contracts. No slices are formed over audio
/// buffers: simultaneous Rust input/output references would forbid in-place use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mpc_guitar_dsp_process(
    state: *mut MpcGuitarDsp,
    inputs: *const *const f32,
    outputs: *const *mut f32,
    num_inputs: i32,
    num_outputs: i32,
    frames: i32,
    gain_db: f32,
    tone_hz: f32,
    mix_percent: f32,
) {
    let state = unsafe { &mut *state };
    let channels = num_outputs.clamp(0, 2) as usize;
    let target_gain = db_to_gain(gain_db);
    let target_mix = mix_percent * 0.01;
    // Match the original clamp without f32::clamp's panic path. Host sample
    // rates are valid, but this also keeps unwinding code out of the DSP.
    let upper = 0.45 * state.sample_rate;
    let cutoff = if tone_hz < 10.0 {
        10.0
    } else if tone_hz > upper {
        upper
    } else {
        tone_hz
    };
    let coefficient =
        1.0 - unsafe { expf(-2.0 * core::f32::consts::PI * cutoff / state.sample_rate) };

    for frame in 0..frames as usize {
        state.gain += 0.002 * (target_gain - state.gain);
        state.mix += 0.002 * (target_mix - state.mix);
        for channel in 0..channels {
            let input = if !inputs.is_null() && channel < num_inputs as usize {
                unsafe { *inputs.add(channel) }
            } else {
                core::ptr::null()
            };
            let dry = if input.is_null() {
                0.0
            } else {
                unsafe { *input.add(frame) }
            };

            // Author the pedal's per-sample wet signal chain here.
            let wet = dry * state.gain;
            state.filters[channel] += coefficient * (wet - state.filters[channel]);
            let wet = state.filters[channel];
            unsafe {
                *(*outputs.add(channel)).add(frame) = dry + (wet - dry) * state.mix;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::MaybeUninit;

    fn prepared(sr: f32, gain: f32, mix: f32) -> MpcGuitarDsp {
        let mut state = MaybeUninit::uninit();
        unsafe {
            mpc_guitar_dsp_prepare(state.as_mut_ptr(), sr, gain, mix);
            state.assume_init()
        }
    }

    #[test]
    fn dry_audio_is_unchanged_in_place_with_distinct_stereo_inputs() {
        for sr in [44100.0, 48000.0, 96000.0] {
            for frames in [32, 127, 512] {
                let mut state = prepared(sr, 24.0, 0.0);
                let mut left = [0.125; 512];
                let mut right = [-0.3; 512];
                let inputs = [left.as_ptr(), right.as_ptr()];
                let outputs = [left.as_mut_ptr(), right.as_mut_ptr()];
                unsafe {
                    mpc_guitar_dsp_process(
                        &mut state,
                        inputs.as_ptr(),
                        outputs.as_ptr(),
                        2,
                        2,
                        frames,
                        24.0,
                        100.0,
                        0.0,
                    );
                }
                assert_eq!(left, [0.125; 512]);
                assert_eq!(right, [-0.3; 512]);
            }
        }
    }

    #[test]
    fn wet_filter_impulse_matches_analytic_response_without_stereo_leakage() {
        for sr in [44100.0_f32, 96000.0] {
            let mut state = prepared(sr, 0.0, 100.0);
            let mut left = [0.0; 127];
            left[0] = 0.75;
            let right = [0.0; 127];
            let mut out_left = [0.0; 127];
            let mut out_right = [1.0; 127];
            let inputs = [left.as_ptr(), right.as_ptr()];
            let outputs = [out_left.as_mut_ptr(), out_right.as_mut_ptr()];
            unsafe {
                mpc_guitar_dsp_process(
                    &mut state,
                    inputs.as_ptr(),
                    outputs.as_ptr(),
                    2,
                    2,
                    127,
                    0.0,
                    1700.0,
                    100.0,
                );
            }
            let decay = (-2.0 * std::f64::consts::PI * 1700.0 / sr as f64).exp();
            for (n, actual) in out_left.iter().enumerate() {
                let expected = 0.75 * (1.0 - decay) * decay.powi(n as i32);
                assert!((*actual as f64 - expected).abs() < 1e-6);
            }
            assert_eq!(out_right, [0.0; 127]);
        }
    }

    #[test]
    fn gain_and_partial_mix_have_expected_levels_and_reset_clears_history() {
        let mut state = prepared(48000.0, -6.0206, 25.0);
        let left = [0.125; 512];
        let right = [-0.3; 512];
        let mut out_left = [0.0; 512];
        let mut out_right = [0.0; 512];
        let inputs = [left.as_ptr(), right.as_ptr()];
        let outputs = [out_left.as_mut_ptr(), out_right.as_mut_ptr()];
        unsafe {
            mpc_guitar_dsp_process(
                &mut state,
                inputs.as_ptr(),
                outputs.as_ptr(),
                2,
                2,
                512,
                -6.0206,
                2500.0,
                25.0,
            );
        }
        // -6.0206 dB is half amplitude; 75% dry + 25% half-gain = 0.875.
        assert!((out_left[511] - 0.125 * 0.875).abs() < 1e-6);
        assert!((out_right[511] + 0.3 * 0.875).abs() < 1e-6);
        unsafe {
            mpc_guitar_dsp_reset(&mut state, 0.0, 100.0);
            mpc_guitar_dsp_process(
                &mut state,
                core::ptr::null(),
                outputs.as_ptr(),
                0,
                2,
                512,
                0.0,
                2500.0,
                100.0,
            );
        }
        assert_eq!(out_left, [0.0; 512]);
        assert_eq!(out_right, [0.0; 512]);
    }
}
