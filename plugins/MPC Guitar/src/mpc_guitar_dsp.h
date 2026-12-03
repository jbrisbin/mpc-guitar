#pragma once

// Storage shared with Rust's #[repr(C)] MpcGuitarDsp. Rust owns the contents;
// the SDK shell owns the lifetime. Keep field order/types in sync with lib.rs.
struct MpcGuitarDsp
{
    float sample_rate;
    float filters[2];
    float gain;
    float mix;
};

extern "C" {
void mpc_guitar_dsp_prepare(MpcGuitarDsp*, float sampleRate, float gainDb, float mixPercent);
void mpc_guitar_dsp_reset(MpcGuitarDsp*, float gainDb, float mixPercent);
void mpc_guitar_dsp_process(MpcGuitarDsp*, const float* const* inputs, float* const* outputs,
                           int numInputs, int numOutputs, int frames,
                           float gainDb, float toneHz, float mixPercent);
}
