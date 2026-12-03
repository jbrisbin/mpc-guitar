// MPC Guitar - an open-source MPC insert effect plugin
//
// Thin SDK shell: parameters, presets, host state, and the VST2 entry point.
// Audio processing lives in dsp/src/lib.rs: gain -> low-pass tone -> dry/wet.
//
// Rules of the road (the framework enforces most of these for you):
//   * process() runs on the audio thread. Never allocate memory, take locks,
//     print, read files or call anything slow in there.
//   * Parameters are read with get(index) / getBool(index) / getInt(index) and
//     are safe to read from the audio thread at any time.
//   * Parameter 0 is toggled 0 -> 1 -> 0 by the MPC every time it prepares the
//     plugin. Nothing bad may happen when that occurs (no side effects).
//   * The block size told to prepare() is a MAXIMUM. Real blocks are often
//     smaller (32..512 frames at 44100 Hz).
//   * Effects never receive MIDI on the MPC (only instruments do).

#include "mpc_plugin.h"
#include "mpc_guitar_dsp.h"

namespace {

// ---------------------------------------------------------------------------
// HOW TO: parameters are referred to by index. Keeping the indices in an enum
// makes get() calls readable and keeps the order in one place.
// The order here must match the addParam() calls in the constructor.
// The MPC Sample's Knob FX knobs refer to these indices too: "knobs" and
// "shiftKnobs" in plugin.json (see docs/knob-fx.md). Keep them in step.
// ---------------------------------------------------------------------------
enum ParamIndex
{
    kGain = 0,   // dB
    kTone,       // Hz (lowpass cutoff)
    kMix,        // % wet
    kNumParams
};

} // namespace

class MPCGuitar : public mpc::Plugin
{
public:
    MPCGuitar() : mpc::Plugin(makeInfo())
    {
        // -------------------------------------------------------------------
        // HOW TO: declare parameters here, in the same order as ParamIndex.
        //   floatParam(id, name, min, max, default, unit, decimals, skew)
        //   logParam  (id, name, min, max, default, unit, decimals)   <- frequencies, times
        //   intParam  (id, name, min, max, default, unit)
        //   boolParam (id, name, default)
        //   choiceParam(id, name, {"A","B","C"}, defaultIndex)
        // "id" is saved in presets/projects: never rename it once released.
        // "name" is what the MPC shows: keep it short (about 12 characters).
        // -------------------------------------------------------------------
        addParam(mpc::floatParam("gain", "Gain", -24.0f, 24.0f,    0.0f,    "dB", 1));
        addParam(mpc::logParam  ("tone", "Tone", 100.0f, 20000.0f, 20000.0f, "", 0));
        addParam(mpc::floatParam("mix",  "Mix",  0.0f,   100.0f,   0.0f,    "%",  0));

        // Optional built-in presets (plain values, in parameter order).
        addProgram("Clean", {0.0f, 20000.0f, 0.0f});
        addProgram("Warm",  {0.0f, 2500.0f,  100.0f});
        addProgram("Dark",  {0.0f, 800.0f,   100.0f});
    }

    bool formatValue(int index, float plainValue, std::string& out) override
    {
        if (index != kTone) return false;
        // Scale the existing logarithmic knob position, not the frequency.
        // Keep Hz internally so DSP, presets, and saved projects are unchanged.
        out = std::to_string((int)std::lround(100.0f * param(kTone).toNormalised(plainValue)));
        return true;
    }

    // Rust state has fixed storage owned by this instance; no DSP allocation.
    void prepare(double sampleRate, int maxBlockSize) override
    {
        (void)maxBlockSize;
        mpc_guitar_dsp_prepare(&dsp_, (float)sampleRate, get(kGain), get(kMix));
    }

    // Called on resume and after a preset/state load: clear all memory.
    void reset() override
    {
        mpc_guitar_dsp_reset(&dsp_, get(kGain), get(kMix));
    }

    // The audio callback. Inputs and outputs may point to the same memory.
    void process(mpc::ProcessContext& ctx) override
    {
        // Read the SDK's atomic parameters once per block. Rust accepts raw
        // planar pointers so the MPC's in-place buffers remain valid.
        mpc_guitar_dsp_process(&dsp_, ctx.inputs, ctx.outputs,
                              ctx.numInputs, ctx.numOutputs, ctx.numFrames,
                              get(kGain), get(kTone), get(kMix));
    }

    // HOW TO: react instantly to a parameter change (e.g. recompute coefficients).
    // Keep it trivial and side-effect free for parameter 0 (see header comment).
    void parameterChanged(int index, float plainValue) override
    {
        (void)index; (void)plainValue;
    }

    // HOW TO: save extra state beyond the parameters.
    // void saveExtraState(std::vector<uint8_t>& out) override { ... }
    // void loadExtraState(const uint8_t* data, size_t size) override { ... }

private:
    static mpc::PluginInfo makeInfo()
    {
        mpc::PluginInfo info;
        info.name         = "MPC Guitar";
        info.vendor       = "MPC Guitar Project";   // must match plugin.json "manufacturer"
        info.uniqueId     = MPC_FOURCC(kUid[0], kUid[1], kUid[2], kUid[3]);   // must match plugin.json "uid"
        info.version      = 1000;           // 1.0.0.0
        info.isInstrument = false;
        info.numInputs    = 2;
        info.numOutputs   = 2;
        info.tailSamples  = 1;              // 1 = no tail (set to the decay length for delays/reverbs)
        return info;
    }

    static constexpr char kUid[5] = "JGZ1";

    MpcGuitarDsp dsp_{};
};

// This macro creates the exported VSTPluginMain entry point. Keep it last.
MPC_PLUGIN_ENTRY(MPCGuitar)
