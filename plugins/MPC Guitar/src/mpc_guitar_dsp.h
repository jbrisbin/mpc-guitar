#pragma once

#include <cstdint>

// C interface to the Rust DSP in dsp/src/lib.rs.
//
// Ownership: the C++ shell owns every byte of memory. Rust only tells the
// shell how much it needs (the *_floats / *_bytes functions) and interprets the
// contents. Allocate in the constructor or prepare(), never in process().

// Opaque Rust state. Keep the size equal to STATE_BYTES in lib.rs; the shell
// also checks mpc_guitar_dsp_state_bytes() against it at construction.
#define MPC_GUITAR_DSP_STATE_BYTES 16384
struct alignas(16) MpcGuitarDsp
{
    unsigned char opaque[MPC_GUITAR_DSP_STATE_BYTES];
};

// A prepared impulse response. Filled in by mpc_guitar_ir_prepare(); `data`
// points into shell-owned storage that must stay alive and unmoved while used.
struct MpcGuitarIr
{
    const float* data;
    int32_t partitions;
};

extern "C" {
// Sizing (any thread).
int32_t mpc_guitar_dsp_state_bytes(void);
int32_t mpc_guitar_dsp_workspace_floats(int32_t maxIrFrames);
int32_t mpc_guitar_ir_floats(int32_t irFrames);
int32_t mpc_guitar_ir_resampled_frames(int32_t frames, float srcRate, float dstRate);

// IR preparation (NOT real-time).
void mpc_guitar_ir_resample(const float* src, int32_t srcFrames, float srcRate,
                            float* dst, int32_t dstFrames, float dstRate);
// Normalises to 0 dB average gain over 80 Hz-8 kHz (equal weight per octave).
// `sampleRate` is the rate of `samples`. Returns 1 on success, 0 if storage
// is too small.
int32_t mpc_guitar_ir_prepare(MpcGuitarIr* out, float* storage, int32_t storageFloats,
                              const float* samples, int32_t frames, float sampleRate);

// Lifecycle and audio. `workspace` must hold mpc_guitar_dsp_workspace_floats()
// for the longest IR that will be passed to process().
void mpc_guitar_dsp_prepare(MpcGuitarDsp*, float sampleRate, float* workspace,
                            int32_t workspaceFloats, float gainDb, float mixPercent,
                            float wahSensitivity, float wahSweep);
void mpc_guitar_dsp_reset(MpcGuitarDsp*, float gainDb, float mixPercent,
                          float wahSensitivity, float wahSweep);
// Bind shell-owned interleaved stereo storage after prepare(), never in process.
// capacity >= 2 * maximum slice frames + 2. Reset clears this history too.
void mpc_guitar_reverse_prepare(MpcGuitarDsp*, float* ring, int32_t capacity);
// `ir` null = "Direct" (no convolution). Changing `ir` crossfades (~12 ms).
// Tremolo: Hz speed, depth 0..100, phase <0 for free running or [0,1) for
// playhead sync at this block's first sample. Depth zero smoothly bypasses.
// Reverse: duration .05..2 seconds; repeats, duck and level 0..100.
// Level zero preserves the wet signal; duck senses the original stereo input.
// tremAfter: 0 = original order, 1 = tremolo after the complete reverse stage.
// Changes fade wet down/up over 10 ms each, clearing reverse history at zero.
// Drive and driveBlend are 0..100: before the cab, a 250 Hz crossover keeps the
// lows clean and Blend mixes soft-clipped highs. Drive zero fades to exact bypass.
// driveModel selects the clip. Only Soft (0) exists; other indexes are Soft too.
// driveLows is 0 for that split (Clean) and 1 for full-band Soft (Driven).
// Changing Lows while Drive is on crossfades for 10 ms. Drive Off swaps at once.
void mpc_guitar_dsp_process(MpcGuitarDsp*, const MpcGuitarIr* ir,
                            const float* const* inputs, float* const* outputs,
                            int numInputs, int numOutputs, int frames,
                            float gainDb, float toneHz, float mixPercent,
                            float wahSensitivity, float wahSweep,
                            double tremHz, float tremDepth, double tremPhase,
                            float reverseSeconds, float reverseRepeats,
                            float reverseDuck, float reverseLevel, int tremAfter,
                            float drive, float driveBlend,
                            int driveModel, int driveLows);
}
