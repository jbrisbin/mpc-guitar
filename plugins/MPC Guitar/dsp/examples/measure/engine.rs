//! Owns the buffers the C++ shell owns and calls the public C API.
//! Nothing in here reimplements an effect.

use std::ptr;

use mpc_guitar_dsp::{
    MpcGuitarDsp, MpcGuitarIr, mpc_guitar_dsp_prepare, mpc_guitar_dsp_process,
    mpc_guitar_dsp_reset, mpc_guitar_dsp_state_bytes, mpc_guitar_dsp_workspace_floats,
    mpc_guitar_ir_floats, mpc_guitar_ir_prepare, mpc_guitar_ir_resample,
    mpc_guitar_ir_resampled_frames, mpc_guitar_reverse_prepare,
};

/// Plain parameter values, in the same units the audio callback receives.
#[derive(Clone, Debug)]
pub struct Params {
    pub gain_db: f32,
    pub tone_hz: f32,
    pub mix: f32,
    pub wah_sens: f32,
    pub wah_sweep: f32,
    pub trem_hz: f64,
    pub trem_depth: f32,
    pub trem_phase: f64,
    pub reverse_seconds: f32,
    pub reverse_repeats: f32,
    pub reverse_duck: f32,
    pub reverse_level: f32,
    pub trem_after: i32,
    pub drive: f32,
    pub drive_blend: f32,
    /// 0 = Soft. Phase 1 has no other model.
    pub drive_model: i32,
    /// 0 = Clean (split), 1 = Driven (full-band Soft).
    pub drive_lows: i32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            tone_hz: 20_000.0,
            mix: 100.0,
            wah_sens: 50.0,
            wah_sweep: 0.0,
            trem_hz: 2.0,
            trem_depth: 0.0,
            trem_phase: -1.0,
            reverse_seconds: 0.45,
            reverse_repeats: 35.0,
            reverse_duck: 50.0,
            reverse_level: 0.0,
            trem_after: 0,
            drive: 0.0,
            drive_blend: 100.0,
            drive_model: 0,
            drive_lows: 0,
        }
    }
}

struct PreparedIr {
    _storage: Vec<f32>,
    ir: MpcGuitarIr,
}

pub struct Engine {
    storage: Vec<u8>,
    state_off: usize,
    // The DSP keeps raw pointers into these. They must stay allocated.
    #[allow(dead_code)]
    workspace: Vec<f32>,
    #[allow(dead_code)]
    reverse: Vec<f32>,
    irs: Vec<PreparedIr>,
    pub sr: f32,
    /// Host block size. The MPC uses blocks in 32..=512; 128 is the default here.
    pub block: usize,
}

impl Engine {
    pub fn new(sr: f32) -> Self {
        // Long enough for a 1 s cabinet at 96 kHz after the resampler rounds up.
        let max_frames = 100_000i32;
        let bytes = mpc_guitar_dsp_state_bytes().max(0) as usize;
        let mut storage = vec![0u8; bytes + 32];
        let base = storage.as_mut_ptr() as usize;
        let aligned = (base + 15) & !15;
        let state_off = aligned - base;
        let state = aligned as *mut MpcGuitarDsp;
        let floats = mpc_guitar_dsp_workspace_floats(max_frames).max(0) as usize;
        let mut workspace = vec![0f32; floats];
        unsafe {
            mpc_guitar_dsp_prepare(
                state,
                sr,
                workspace.as_mut_ptr(),
                workspace.len() as i32,
                0.0,
                100.0,
                50.0,
                0.0,
            );
        }
        // Same history length as MPCGuitar::prepare: 4 s of stereo, plus 2.
        let reverse_cap = (4.0 * f64::from(sr)).ceil() as usize + 2;
        let mut reverse = vec![0f32; reverse_cap * 2];
        unsafe {
            mpc_guitar_reverse_prepare(state, reverse.as_mut_ptr(), reverse_cap as i32);
        }
        Self {
            storage,
            state_off,
            workspace,
            reverse,
            irs: Vec::new(),
            sr,
            block: 128,
        }
    }

    fn state(&mut self) -> *mut MpcGuitarDsp {
        unsafe { self.storage.as_mut_ptr().add(self.state_off) as *mut MpcGuitarDsp }
    }

    pub fn reset(&mut self, params: &Params) {
        unsafe {
            mpc_guitar_dsp_reset(
                self.state(),
                params.gain_db,
                params.mix,
                params.wah_sens,
                params.wah_sweep,
            );
        }
    }

    /// Resample and prepare one cabinet the way the shell does. The index is
    /// passed back to [`Self::process`].
    pub fn load_ir(&mut self, samples: &[f32], src_rate: f32) -> usize {
        let frames = mpc_guitar_ir_resampled_frames(samples.len() as i32, src_rate, self.sr).max(0);
        let mut resampled = vec![0f32; frames as usize];
        if frames > 0 && !samples.is_empty() {
            unsafe {
                mpc_guitar_ir_resample(
                    samples.as_ptr(),
                    samples.len() as i32,
                    src_rate,
                    resampled.as_mut_ptr(),
                    frames,
                    self.sr,
                );
            }
        }
        let n = mpc_guitar_ir_floats(frames).max(0) as usize;
        let mut storage = vec![0f32; n];
        let mut uninit = std::mem::MaybeUninit::<MpcGuitarIr>::uninit();
        let ok = unsafe {
            mpc_guitar_ir_prepare(
                uninit.as_mut_ptr(),
                storage.as_mut_ptr(),
                n as i32,
                if resampled.is_empty() {
                    ptr::null()
                } else {
                    resampled.as_ptr()
                },
                frames,
                self.sr,
            )
        };
        assert_eq!(ok, 1, "IR prepare refused {frames} frames into {n} floats");
        self.irs.push(PreparedIr {
            _storage: storage,
            ir: unsafe { uninit.assume_init() },
        });
        self.irs.len() - 1
    }

    pub fn process(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        params: &Params,
        ir: Option<usize>,
    ) {
        assert_eq!(left.len(), right.len());
        let ir_copy = ir.map(|index| self.irs[index].ir);
        let ir_ptr = ir_copy
            .as_ref()
            .map(|value| value as *const MpcGuitarIr)
            .unwrap_or(ptr::null());
        let block = self.block.max(1);
        let mut offset = 0;
        while offset < left.len() {
            let n = block.min(left.len() - offset);
            self.process_at(left, right, offset, n, params, ir_ptr);
            offset += n;
        }
    }

    fn process_at(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        offset: usize,
        n: usize,
        params: &Params,
        ir: *const MpcGuitarIr,
    ) {
        let l = unsafe { left.as_mut_ptr().add(offset) };
        let r = unsafe { right.as_mut_ptr().add(offset) };
        let inputs = [l as *const f32, r as *const f32];
        let outputs = [l, r];
        unsafe {
            mpc_guitar_dsp_process(
                self.state(),
                ir,
                inputs.as_ptr(),
                outputs.as_ptr(),
                2,
                2,
                n as i32,
                params.gain_db,
                params.tone_hz,
                params.mix,
                params.wah_sens,
                params.wah_sweep,
                params.trem_hz,
                params.trem_depth,
                params.trem_phase,
                params.reverse_seconds,
                params.reverse_repeats,
                params.reverse_duck,
                params.reverse_level,
                params.trem_after,
                params.drive,
                params.drive_blend,
                params.drive_model,
                params.drive_lows,
            );
        }
    }

    /// Reset, run 50 ms of silence so 10 ms smoothers settle, then render dual-mono.
    pub fn play(&mut self, input: &[f32], params: &Params, ir: Option<usize>) -> Vec<f32> {
        self.reset(params);
        let preroll = (0.050 * f64::from(self.sr)) as usize;
        let mut left = vec![0.0; preroll + input.len()];
        left[preroll..].copy_from_slice(input);
        let mut right = left.clone();
        self.process(&mut left, &mut right, params, ir);
        left.split_off(preroll)
    }

    /// Render from a reset with no silence preroll. Sample 0 is the first
    /// sample after `mpc_guitar_dsp_reset`.
    pub fn play_from_reset(
        &mut self,
        input: &[f32],
        params: &Params,
        ir: Option<usize>,
    ) -> Vec<f32> {
        self.reset(params);
        let mut left = input.to_vec();
        let mut right = input.to_vec();
        self.process(&mut left, &mut right, params, ir);
        left
    }

    /// Host-style render: `at(block_start)` supplies the parameters for that block.
    /// The caller resets first when a settled start is required.
    pub fn process_varying(
        &mut self,
        input: &[f32],
        block: usize,
        mut at: impl FnMut(usize) -> (Params, Option<usize>),
    ) -> Vec<f32> {
        let saved = self.block;
        self.block = block.max(1);
        let mut left = input.to_vec();
        let mut right = input.to_vec();
        let mut offset = 0;
        while offset < left.len() {
            let n = self.block.min(left.len() - offset);
            let (params, ir) = at(offset);
            self.process(
                &mut left[offset..offset + n],
                &mut right[offset..offset + n],
                &params,
                ir,
            );
            offset += n;
        }
        self.block = saved;
        left
    }
}
