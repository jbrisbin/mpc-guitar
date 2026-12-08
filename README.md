# MPC Guitar

An open-source Rust DSP starter project for a guitar-pedal insert effect on
Akai MPC standalone hardware. A thin C++ shell uses the official
[inMusic MPC Plugin SDK](https://github.com/inmusic-software/mpc-plugin-builder-sdk),
not a desktop VST SDK or a firmware modification.

The effect is a zero-latency impulse-response (cabinet) convolver with an
optional Touch Wah, split-band drive, tremolo and ducked reverse echo: stereo input → touch wah
→ drive → convolution
with the selected IR → gain → tone (full range at Tone 100, low-pass below that) → tremolo → reverse echo → dry/wet mix.
Sweep, Drive, Depth and Echo Level default to Off. Separate WAH, TREM, REVERSE and DRIVE pages
leave MAIN unchanged; tremolo Rate selects free Hz speeds or playhead-locked beat
divisions. Reverse Time selects milliseconds or tempo-derived straight/dotted/triplet
slice lengths, without bar alignment. Its stereo-linked input detector ducks only echoes.
IRs are WAV files in [`plugins/MPC Guitar/irs/`](plugins/MPC%20Guitar/irs/README.md),
embedded into the plugin at build time. DRIVE clips only the highs above 250 Hz;
there is no amp model yet.

## Requirements

- Git and Python **3.9+**, including the `venv` module and pip.
- Rust installed through [rustup](https://rustup.rs/), with `cargo` and `rustc`
  on PATH. `rust-toolchain.toml` pins Rust **1.100.1** and both MPC ARM targets.
- macOS, Linux, or Windows. The optional Makefile shortcuts require GNU Make
  and a Unix-like shell (macOS/Linux); direct Python commands work on Windows.
- Internet access for the first build. The SDK automatically installs the Zig
  C++ cross-compiler in its private `.sdk-tools/` directory if Zig is not already
  available. No JUCE, Steinberg SDK, Docker, or ARM toolchain installation is needed.
- For hardware testing: **MPC OS 3.10.1 or later**, with Preferences →
  Enhancements (Beta) → **Enable Enhancements** and **External Plugin Support**
  switched on. MPC OS 3.10 is not sufficient.

## Get started

From the repository root:

```sh
python3 tools/build.py --setup-sdk
rustup toolchain install
python3 tools/build.py
```

Use `python` instead of `python3` if that is your Python command on Windows.
Clone this repository normally; no Git submodules are required. `make setup`
(or the first build) downloads SDK **1.1** into the ignored
`vendor/mpc-plugin-builder-sdk/` directory and checks out revision
`c2a720c87dd68cec2d95fe0382099f9b279c3707`, pinned in `tools/build.py`.
Subsequent builds verify that revision without accessing the network. A checkout
at a different revision is rejected, not overwritten. This also lets the SDK
and project use different Git object formats.

The full build creates native test code, both MPC ARM libraries, touchscreen
and Q-Link skins, and `version.xml`, then validates the installable folder:

`plugins/MPC Guitar/build/MPC Guitar Project - VST - MPC Guitar/`

Both ARM builds are included so you do not have to choose an MPC model now.
The native library is for testing on your computer, not installation on the MPC.

### Amp orbs

`.agents/setup` prepares fresh orbs automatically once it is on the default
branch. It installs missing Debian packages, the Rust toolchain and ARM targets
from `rust-toolchain.toml`, and the pinned SDK. Running `make package` during
setup also prepares Zig and the host simulator, builds both MPC architectures,
and runs validation and tests. Repeated runs reuse installed tools and caches.
Rust is added to the login-shell PATH so later commands can use `cargo` and
`rustc`. No secrets, background services, or resume script are required.

## Daily commands

```sh
make build       # Native + ARM32 + ARM64, generated skins, validation
make test        # Rust DSP + parameter display tests + SDK host simulator
make package     # Full build + host tests, then an installable zip
```

### Measure the DSP

[`docs/sound-quality.md`](docs/sound-quality.md) is an audit of the current effects and a prioritized list of sound and CPU changes. The audio path is unchanged by the measurement tool. From the repository root:

```sh
cargo run --release --locked \
  --manifest-path "plugins/MPC Guitar/dsp/Cargo.toml" \
  --features harness --example measure -- \
  --out "plugins/MPC Guitar/build/measure"
```

Add `--di path/to/guitar.wav` to render a real DI as well. The `harness` feature exists only so that example can link the standard library. Leave it off for the plugin build, and do not reuse `plugins/MPC Guitar/build/rust` as the example's `--target-dir`.

`make native` is a fast compile/parameter-dump check. `make validate` rebuilds
and explicitly reruns validation. To select a Python interpreter, use
`make PYTHON=python`.

Without Make, run these from the repository root after the full build:

```sh
cargo test --locked --manifest-path "plugins/MPC Guitar/dsp/Cargo.toml" --target-dir "plugins/MPC Guitar/build/rust"
python3 tools/test_plugin.py "plugins/MPC Guitar/build/native/mpc-guitar.so"
vendor/mpc-plugin-builder-sdk/.sdk-tools/host_sim "plugins/MPC Guitar/build/native/mpc-guitar.so" test --seconds 3 --wav "plugins/MPC Guitar/build/test.wav"
python3 vendor/mpc-plugin-builder-sdk/tools/package.py "plugins/MPC Guitar"
```

For the native library paths, replace `.so` with `.dylib` on macOS; on Windows,
use `host_sim.exe` and `.dll`. The zip is written to
`plugins/MPC Guitar/dist/mpc-guitar-1.9.0-mpc.zip`.

The native VST tests also supply controlled transport inputs to verify free
tremolo and playhead sync through tempo changes, stops, seeks and reported
loop wraps. Actual MPC loop/seek reporting, touchscreen interaction and ARM
CPU use still need hardware testing; see the plugin README.

The host simulator checks MPC-style loading, parameter automation, varying
block sizes, in-place audio, state round-trips, and finite output. It is not an
MPC touchscreen renderer or a replacement for listening and testing on hardware.
Rust and SDK source are pinned. The SDK currently chooses its Zig version
automatically, so this is not a fully locked, bit-for-bit build environment.

Use **this repository's `tools/build.py`**, not the SDK's build script directly:
it compiles the Rust static library for each architecture and links it into the
SDK shell, then reuses the SDK's skins, manifest, and validation steps without
changing the SDK source. Supported targets are `all` (default), `native`,
`arm32`, and `arm64`, using Zig; for example, `python3 tools/build.py --target
native --debug` includes debug information in both languages. The optional SDK
desktop-bundle, GCC, and Docker build modes are not integrated with Rust here.
Linux native, macOS (Apple Silicon) native, and both ARM builds are verified;
Windows native builds still need validation. On macOS, zig's linker does not
support symbol export lists, so the native test library also exports the Rust
C ABI; this does not affect the MPC builds.

## Author your pedal

- [`plugins/MPC Guitar/irs/`](plugins/MPC%20Guitar/irs/README.md): **factory
  IR WAV files**. `tools/build.py` validates and embeds them; each becomes a
  choice on the **Cab** parameter after **Direct** (no IR). Only add IRs you
  may redistribute.
- **Your own IRs need no rebuild:** copy WAVs into `Content/IRs/` inside the
  installed plugin folder on the MPC, then reload the plugin. They follow the
  factory IRs on Cab. To try this on your computer, set `MPC_PLUGIN_FOLDER` to
  a folder containing `Content/IRs/` before loading the native library.
- [`plugins/MPC Guitar/dsp/src/lib.rs`](plugins/MPC%20Guitar/dsp/src/lib.rs):
  **the sound**. Rust does convolution, IR resampling/normalisation/partitioning,
  gain, filtering, smoothing, and mixing. The convolver runs the first 128 IR
  taps as a direct-form FIR and the rest as uniformly partitioned FFT
  convolution, so it adds no latency; IR changes crossfade. Tests compare it
  with direct convolution and exercise the public C interface.
- [`plugins/MPC Guitar/src/MPCGuitar.cpp`](plugins/MPC%20Guitar/src/MPCGuitar.cpp):
  the SDK shell and housekeeping: parameters, presets, saved state, host
  callbacks, decoding embedded IRs, preparing them per sample rate, owning all
  DSP memory, and passing the selected IR and planar buffers to Rust.
- [`plugins/MPC Guitar/src/mpc_guitar_dsp.h`](plugins/MPC%20Guitar/src/mpc_guitar_dsp.h):
  the C interface. Rust's state is an opaque, fixed-size block; variable-size
  buffers are sized by Rust and allocated by C++.
- [`plugins/MPC Guitar/skins/TUI.json`](plugins/MPC%20Guitar/skins/TUI.json): the
  hand-written pedal pages, including the CHAIN overview and Before/After echo
  tremolo-order switch. The original MAIN/WAH/TREM/REVERSE pages are unchanged.
  `skins/background.png` is the faceplate artwork; `skins/Q-Links.json` preserves
  the hardware mapping. The SDK copies these files verbatim, without generating
  a grid layout. See the plugin README's **Editing the skin** section.
- [`plugins/MPC Guitar/plugin.json`](plugins/MPC%20Guitar/plugin.json): identity,
  version, library paths, and MPC Sample knob mapping.
- [`plugins/MPC Guitar/README.md`](plugins/MPC%20Guitar/README.md): parameter and
  install reference included in the packaged zip.
- [`vendor/mpc-plugin-builder-sdk/docs/dsp-cookbook.md`](vendor/mpc-plugin-builder-sdk/docs/dsp-cookbook.md):
  C++ DSP examples for reference; the SDK's C++ helpers are not Rust libraries.

Keep UID **`JGZ1`** identical in the manifest and C++. Once you start saving MPC
projects, preserve the parameter IDs (`gain`, `tone`, `mix`, `ir`) and their order;
append new parameters rather than inserting or renaming them. Touch Wah uses
indices 4–5; tremolo Rate and Depth use 6–7; reverse Time, Repeats, Duck and
Echo Level use 8–11; CHAIN's Trem Position uses 12 (`trem_position`); DRIVE's
Drive and Blend use 13–14 (`drive`, `drive_blend`). Model and Lows use 15–16
(`drive_model`, `drive_lows`): Model is Soft, and Lows Clean is the current
250 Hz split. Lows Driven runs that same clipper on the full band. Legacy
states and factory programs use Before echo; new states save either order.
Switching uses a 10 ms wet fade down/up and clears echo tails, not a seamless
morph. Detectors and dry audio always use original input. Existing MPC Sample
assignments are unchanged; it cannot edit order. Keep presets,
UI controls, and knob mappings in sync. Parameter 0 must remain side-effect-free
because the MPC nudges it during load. Projects save Cab by IR name as well as
by index, so the Cab list may differ between installs.

The Rust crate uses `no_std`, has no external crates or heap allocator, and
uses the C math library. The C++ shell owns all DSP memory for every plugin
instance: the opaque Rust state, prepared IRs, and the convolution workspace.
Raw audio pointers support the MPC's in-place buffers; do not turn aliased
input/output buffers into simultaneous Rust slices or references.

Never allocate memory, lock, log, access files, or panic in the audio callback.
IRs are rebuilt in `prepare()` only when the sample rate changes.
Handle the actual frame count and smooth audible parameter changes. Rust uses
abort-on-panic (including an abort-only exception personality for precompiled
core); bugs terminate the host rather than unwinding across the C boundary.
Rust does not isolate the plugin from the MPC. The plugin supports stereo
in-place processing; Gain affects only the wet path, not the dry signal.

## Test on an MPC

1. Run `make package` (or the full build and simulator commands above).
2. Copy the whole **MPC Guitar Project - VST - MPC Guitar** folder from `build/` into
   **VST2 Plugins** at the root of an SD card, USB drive, or MPC internal drive.
   Keep its name and contents intact. Alternatively, extract the zip there;
   copy only the plugin folder, not `INSTALL.txt` or the top-level README.
3. On MPC OS **3.10.1+**, enable **Enable Enhancements** and
   **External Plugin Support** under Preferences → Enhancements (Beta).
4. Add **MPC Guitar** from **External Plugins** to an insert slot. Start at a
   low monitoring level; it loads fully wet with the first IR.
5. Check all controls (Cab is on Q-Link 16 / Program-mode Q-Link 4) and presets,
   save/reload a project, and watch CPU with your longest IR.
   After replacing a build, remove and re-add the effect; restart if skins changed.

For builds made before the manufacturer was renamed, back up your MPC projects
and remove the previous plugin folder before installing the renamed folder.
Do not leave two copies with the same UID installed. See the plugin README's
update notes; existing projects may require the insert to be reselected.

Third-party plugins run inside the MPC process and are not supported by
inMusic. Save your work before testing. A bad plugin can crash the MPC; remove
its folder from `VST2 Plugins` to recover. No hardware or network installation
is performed by any of this project's Make targets.

The effect also targets **MPC Sample Knob FX** on firmware **1.4.0+**: enable
MIDI Config → Dev Enhancements (Beta) → Custom Plug-In Support, and copy the
plugin folder to `VST2 Plugins` on its microSD card through SD Card Access mode.
Knobs 1–3 map to Gain, Tone, Mix; SHIFT + knob 1 selects Cab. See the SDK's
[`docs/knob-fx.md`](vendor/mpc-plugin-builder-sdk/docs/knob-fx.md) for the full procedure.

## License

The starter derives from the SDK's MIT-licensed effect template and framework.
The copyright and MIT notice are retained in the plugin README, which is
included in distribution archives. The SDK retains its own
[`LICENSE`](vendor/mpc-plugin-builder-sdk/LICENSE). No proprietary firmware or
Steinberg SDK files are required.
