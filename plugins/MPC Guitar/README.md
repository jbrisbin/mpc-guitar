# MPC Guitar

An insert effect plugin for Akai MPC standalone hardware, by Jon Brisbin.
The DSP is written in Rust, with a thin C++ shell retaining the official SDK's
parameters, presets, plugin loading, and saved-state support.

This is an editable guitar-pedal development starter, not a finished pedal
emulation. Stereo input passes through gain and a one-pole low-pass tone
control on the wet path, then blends with the dry input. It loads at **0% Mix**
for unchanged dry audio. Raise Mix to hear the processing. No distortion,
amp, cabinet, modulation, or delay model is implemented yet.

## Controls and presets

The MPC touchscreen has one **MAIN** page; Gain, Tone, and Mix form a single
Q-Link row group.

| Parameter | Range | Default | Purpose |
| --- | --- | --- | --- |
| Gain | −24 to +24 dB | 0 dB | Wet-path level; does not affect dry audio |
| Tone | 100 to 20,000 Hz | 20,000 Hz | Wet-path low-pass cutoff, limited below Nyquist |
| Mix | 0–100% | 0% | Dry/wet blend; 0% passes the input unchanged |

Programs: **Clean** (dry), **Warm** (2,500 Hz, fully wet), and **Dark**
(800 Hz, fully wet). All start at 0 dB gain. Positive Gain can clip on loud
inputs; this starter has no output limiter. DSP is lightweight, but actual MPC
CPU use and latency must be checked on hardware.

## Build

From the repository root (not this plugin directory):

```sh
python3 tools/build.py --setup-sdk
rustup toolchain install
python3 tools/build.py
python3 vendor/mpc-plugin-builder-sdk/tools/package.py "plugins/MPC Guitar"
```

Requires Python 3.9+ and Rust through rustup (Cargo on PATH). Rust 1.100.1 and
both ARM targets are pinned by `rust-toolchain.toml`. The build script downloads
the SDK at a fixed Git revision into an ignored vendor directory (no submodules);
the SDK fetches Zig on the first build. Use `python` if that is your Python
command. Always use the
project build script above so Rust is compiled and linked too. The root README
documents the host simulator and `make build`, `make test`, and `make package`
shortcuts. `make test` includes the Rust DSP tests. Only the Zig toolchain and
native/ARM32/ARM64/all targets are integrated; native macOS/Windows builds have
not yet been verified.

## Install and test

Requires **MPC OS 3.10.1+** with Preferences → Enhancements (Beta) →
**Enable Enhancements** and **External Plugin Support** enabled. Copy the entire
`Jon Brisbin - VST - MPC Guitar` folder into `VST2 Plugins` at the root of an MPC
drive, SD card, or USB drive, then select **External Plugins → MPC Guitar** in
an insert slot. Save your work first: third-party plugins run in-process,
can crash the MPC, and are not supported by inMusic. Test controls, presets,
CPU, and project save/reload before relying on it. If updating the skin, restart
the MPC; remove the plugin folder to uninstall.

Also compatible with **MPC Sample Knob FX** (firmware **1.4.0+**): enable
MIDI Config → Dev Enhancements (Beta) → Custom Plug-In Support, then install
through the microSD card in SD Card Access mode. Knobs 1–3 are **Gain**, **Tone**,
and **Mix**; SHIFT knobs are unassigned. The Sample has no plugin edit screen.

## Project layout

- `plugin.json` - manifest (name, manufacturer, uid). The `uid` must match the C++ `uniqueId`.
- `dsp/src/lib.rs` - Rust audio processing and DSP tests; author the pedal here.
- `dsp/Cargo.toml` and `dsp/Cargo.lock` - dependency-free Rust static library.
- `src/MPCGuitar.cpp` - thin SDK shell (parameters, presets, host callbacks).
- `src/mpc_guitar_dsp.h` - C ABI functions and state layout shared with Rust.
- `ui.json` - which parameters appear on the MPC screen, in which order.
- `build/` - build output (the deployable `Jon Brisbin - VST - MPC Guitar` folder lives here).
- `dist/` - zips produced by `package.py`.

Keep UID `JGZ1`, parameter IDs, and parameter order stable after saving projects.
Append new parameters and update the UI, presets, and Knob FX mappings together.
Add your pedal processing in `dsp/src/lib.rs`; keep allocation, locks, logging,
file access, and panics off the audio thread. The `no_std` DSP uses fixed storage,
links no Rust allocator, and aborts instead of unwinding across the C interface.
Keep its `#[repr(C)]` state layout in sync with `src/mpc_guitar_dsp.h`. Input
and output audio buffers may alias; preserve raw-pointer in-place processing.

## License and attribution

Derived from the official inMusic MPC Plugin SDK effect template and framework.
The Rust filter and smoothing code are ported from that MIT-licensed template.
No Steinberg SDK or proprietary MPC firmware code is included.

MIT License

Copyright (c) 2026 inMusic Brands, Inc.
Copyright (c) 2026 Jon Brisbin

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

"VST" is a trademark of Steinberg Media Technologies GmbH. "MPC" and "Akai
Professional" are trademarks of inMusic Brands, Inc. This project contains no
code from Steinberg's VST SDK.
