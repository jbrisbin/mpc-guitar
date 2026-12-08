# MPC Guitar

An open-source insert effect plugin for Akai MPC standalone hardware.
The DSP is written in Rust, with a thin C++ shell retaining the official SDK's
parameters, presets, plugin loading, and saved-state support.

It is an impulse-response (IR) convolver for guitar cabinets with an optional
two-control Touch Wah, split-band drive, free/playhead-synced tremolo and ducked reverse echo. On
the wet path, stereo input passes through the wah, then the drive, then the selected IR, gain, a one-pole tone control (bypassed at Tone 100),
tremolo and reverse echo, then blends with the original dry input.
The **CHAIN** page can put tremolo after reverse echo instead. It loads
with **Sweep Off**, **Drive Off**, **Depth Off** and **Echo Level Off** at
**100% Mix** with the first embedded IR selected. Convolution adds **no
latency**. DRIVE is a pedal-style overdrive, not an amp model; for amp
character, put an amp before it.

IRs come from two places:

- **Factory IRs:** six distinct cabinets embedded at build time from `irs/`
  (see `irs/README.md`), so the plugin works out of the box.
- **Your IRs (recommended):** the cabinets you actually want to play through.
  Copy WAV files onto the MPC, into `Content/IRs/` inside the installed plugin
  folder. No rebuild is needed: remove and re-add the
  plugin (or reload the project) and they appear after the factory IRs. See
  `Content/IRs/README.txt`, which also lists free IR sources. Up to 64 are
  loaded; unreadable files are skipped.

Each IR is mixed to mono, resampled to the MPC's rate, truncated to 1 s, and
levelled to 0 dB average gain over the guitar range (80 Hz–8 kHz, equal weight
per octave). Guitar comes out at about its dry level, and switching cabs keeps
a similar loudness; individual resonances can still peak above that. Every
loaded IR is kept in memory, prepared for the current sample rate, so very many long IRs use noticeable RAM (about 1 MB
per second of IR at 48 kHz).

Projects save the selected IR by name as well as by position, so adding or
removing IRs does not switch a project to a different cab. If a project's IR
is no longer installed, the Cab position it was saved with is used. Cab, Rate,
Time, Trem Position and Lows are discrete on the MPC: each click of the knob
moves one entry, because the skin lists every choice. After you add or remove
WAVs in `Content/IRs/`, remove and re-add the effect so Cab's step list is
rewritten to the cabinets that actually loaded. Model stays a single Soft
choice until more clips are added; a one-entry list is not given a step.

When updating the plugin, keep your IRs: copy `Content/IRs/` out first, or
replace only the `VST/` folder and the other files rather than the whole
plugin folder.

## Controls and presets

The original **MAIN** page is unchanged; Gain, Tone, Mix, and Cab form a
single Q-Link row group (Q-Links 13–16 in Screen mode, 1–4 in Program mode).
Its custom pedal skin uses an ivory background, burgundy accents, and four
staggered rotary controls. Mix is a knob, not a fader. **Cab** is a knob too:
turning or dragging it moves through Direct and then the IRs, and its
value shows the selected name. The knob artwork sweeps smoothly while the
plugin rounds its position to the nearest choice. Double-tap or Enter opens the
large knob editor, not a list.

| Parameter | Range | Default | Purpose |
| --- | --- | --- | --- |
| Gain | −24 to +24 dB | 0 dB | Wet-path level; does not affect dry audio |
| Tone | 0–100 | 100 | Wet-path low-pass; 0 = 100 Hz, 100 = full range (the one-pole is bypassed). Warm and Dark keep the filter |
| Mix | 0–100% | 100% | Dry/wet blend; 0% passes the input unchanged |
| Cab | Direct, factory IRs, then your IRs | first IR | Impulse response; Direct = no convolution. One Q-Link click selects the next cabinet. Changes crossfade over ~12 ms |
| Sensitivity | 0–100 | 50 | WAH page: how easily the input opens the filter; does not boost audio gain |
| Sweep | Off (0)–100 | Off | WAH page: upward filter movement; zero bypasses the wah |
| Rate | 0.25–16 Hz speeds, then 1/1–1/32 Sync divisions | 2 Hz | TREM page: free speed or playhead-locked note length |
| Depth | Off (0)–100 | Off | TREM page: stereo-linked volume pulse on the wet path |
| Time | 50–2000 ms choices, then straight/dotted/triplet Sync | 450 ms | REVERSE page: reversed slice duration |
| Repeats | 0–100 | 35 | REVERSE page: dark feedback, capped at 75% |
| Duck | Off (0)–100 | 50 | REVERSE page: incoming guitar suppresses echoes, not direct audio |
| Echo Level | Off (0)–100 | Off | REVERSE page: echo added within the wet path, before MAIN Mix |
| Trem Position | Before echo, After echo | Before echo | CHAIN page: pulse the audio captured by reverse, or the complete live + echo output |
| Drive | Off (0)–100 | Off | DRIVE page: amount into the selected clip; zero bypasses |
| Blend | 0–100 | 100 | DRIVE page: share of the driven path; 0 leaves that path clean |
| Model | Soft | Soft | DRIVE page: which clip. Soft is the current tanh. Further models append |
| Lows | Clean, Driven | Clean | DRIVE page: Clean keeps the 250 Hz split. Driven runs the clip on the full band |

### Split-band drive (1.8.0)

Open **DRIVE** on the fifth function key. Screen mode Q-Links 13–14 control
**Drive** and **Blend**. Play palm-muted low-E chugs into a ringing E5: the
chugs stay tight while the chord crunches.

A fixed 250 Hz Linkwitz-Riley (4th-order) crossover splits the signal after
the Touch Wah. The low band stays clean; the high band passes through a
2× oversampled, anti-aliased tanh soft clipper with up to 40 dB of
pre-gain. A 15 Hz high-pass on the clipper output removes the offset of an
asymmetric clip; the clean low band is not filtered. Blend mixes driven and
clean highs, then both bands enter the
selected cab together, so the cab voices the whole sound. With Cab Direct the
drive is heard unvoiced. Output is level-compensated around a moderate pick
level, so turning up Drive mostly adds grit; very hard or very soft playing
still changes level. Use MAIN Gain to trim. Drive and Blend smooth over 10 ms;
Drive Off fades to an exact bypass. The detectors (wah, duck) still use the
original input.

Parameters **13–14**, IDs **`drive`** and **`drive_blend`**, then **15–16**,
IDs **`drive_model`** and **`drive_lows`**, are appended. Old projects and all
factory programs load with Drive Off, Model Soft, and Lows Clean. The MPC
Sample's six knobs are unchanged and cannot edit drive.

**1.9.0:** Model and Lows sit on DRIVE Q-Links 15 and 16. Model publishes
Soft only. Lows Clean is the split above. Lows Driven runs the same clipper
on the whole signal, with the dry path delayed to match the halfband while
Drive is on. Changing Lows while Drive is on crossfades for 10 ms. Drive Off
swaps at once and stays an exact bypass.

**1.8.1:** DRIVE moves to the fifth function key and CHAIN to the sixth, so
the overview is last. CHAIN's top row now has four narrower cards, Touch Wah →
Drive → Cab → Gain/Tone; tap Drive to see its role and live Blend. The tremolo
and reverse row, Trem Position (still Q-Link 13 on CHAIN) and saved order are
unchanged. A six-tab skin loaded on an MPC Live III; other models are untested.

**Still check on MPC:** the six function keys on other models, Q-Link and
touch behavior, listening with real guitar and bass, and ARM CPU. The
offline audition and native tests use synthetic plucked-string phrases.

### Signal chain and order (1.6.0)

**1.6.1 skin correction:** 1.6.0 omitted the required `handleName` payload
on the four order-dependent stage component instances. This violates the MPC
skin format and can reject the whole UI. 1.6.1 supplies and binds those handles;
the DSP and saved routing are unchanged. A regression check now covers this
required field, which the SDK validator and host simulator did not check.
Device testing confirmed all five tabs load, but exposed missing page labels.

**1.6.2 display correction:** page-level labels now bind directly to a valid
parameter instead of the custom-component-only `Data` handle. Device photos
showed these labels missing while the equivalent labels inside bound controls
rendered correctly. CHAIN now uses two rows of wider cards, 30 px stage titles,
26 px dark values and explanations, and 28 px order-button captions. Envelope
and sync details are in the relevant stage inspector, rather than a tiny legend.
Audio processing, preset/state formats and hardware assignments are unchanged.

**1.6.3 touch correction:** transparent, full-card button targets now sit above
the titles and values on all stage cards and both order choices, so text cannot
obstruct the touch target. Device testing confirmed reliable whole-card taps,
working order buttons and visible headings. Browser previews and the host
simulator alone cannot verify firmware text rendering or touch behavior.

Open **CHAIN** on the sixth function key. The diagram shows the actual wet
path, its live parameter values, and the untouched original-input bypass to
the final Mix. Tap a stage to inspect its role and find its editing page;
this does not change audio or navigate away. Tap Cab for the full selected IR
name. MAIN, WAH, TREM, REVERSE and DRIVE remain editing pages, not routing slots:
changing pages never changes the sound.

**Trem Position** is a two-position switch, also on CHAIN's Screen mode
**Q-Link 13**. Focus it to use the data wheel; Enter opens the existing editor.
Only tremolo and reverse exchange places. Wah, Drive, Cab, Gain/Tone and final Mix
stay fixed; stages cannot be freely dragged or reordered.

- **Before echo · original:** preserves the 1.5.0 processing order. A picked
  chord's volume pulse is recorded into the backwards swells and feedback;
  old echoes need not line up with the current pulse.
- **After echo · pulse tails:** reverse captures the unpulsed wet phrase, then
  tremolo pulses live wet audio and audible tails together. Let a chord ring
  into reverse echo at high Depth to hear the difference. Tremolo no longer
  affects what is captured in reverse feedback.

Both orders leave the original-input wah and duck detectors unchanged. Tremolo
Sync still follows playing + BPM + PPQ; reverse Sync uses BPM duration even
while stopped, without playhead alignment. Free tremolo still runs stopped.
Global Mix always blends the entire wet result with untouched input. With
Depth Off, or with Echo Level Off and no audible echoes, settled orders sound
the same; order is most useful with both effects audible.

Treat order as a **setup choice**. When Depth is off and the echo is idle
(Echo Level off, nothing still ringing), the order changes immediately. When
tremolo or echo can still be heard, a running change fades only the wet output
down over 10 ms, clears reverse history at silence, swaps order, then fades up
over 10 ms. The dry contribution never fades and detector/tremolo timing state
is retained. Rapid requests can reverse the fade before the swap. Changing
order while an echo is ringing discards old tails even at Depth Off; avoid
automating it for rhythmic effects. Saved routes start directly on load.

Parameter **12**, ID **`trem_position`**, is appended; all original indices,
UID and hardware assignments remain unchanged. Old projects, including 1.5.0
states loaded over an active After echo instance, restore **Before echo**.
All factory programs use that original order. New projects save the choice.
The MPC Sample's six fixed knobs remain Gain/Tone/Mix/Cab/Sens/Sweep: it cannot
edit order, tremolo or reverse and has no CHAIN screen.

Native host tests check both orders against independently calculated audio,
feedback and duck behavior, 44.1/48 kHz, partial Mix, variable/in-place buffers,
rapid switching, discarded tails and legacy state loading. **Still check on
MPC:** hardware focus/Q-Link/Enter behavior, project save/reload and ARM CPU
while switching under load. History is invalidated in constant time rather
than zeroing the preallocated buffer inside the audio callback. Skin
previews are software approximations, not firmware renders. Start quietly.

### Ducked reverse echo (1.5.0)

Open **REVERSE** on the fourth function key. Screen mode Q-Links 13–16 control
**Time**, **Repeats**, **Duck**, **Echo Level**. Existing MAIN/WAH/TREM pages,
Program mode and all six MPC Sample knob assignments remain unchanged.
The Sample cannot edit reverse controls; Echo Level is Off in all factory programs.

Time is a stepped selector: **50, 75, 100, 150, 200, 300, 450, 600, 800, 1000,
1500, 2000 ms**, followed by **1/2, 1/4, 1/8, 1/16** notes, each with straight,
**D** (dotted, 1.5×) and **T** (triplet, 2/3×) choices labeled Sync. For example,
1/8D at 100 BPM gives 450 ms. Sync uses the latest valid BPM per block, even
when stopped and without PPQ; it controls duration, **not bar alignment**.
Missing/invalid tempo holds the last valid duration, or 450 ms before the first
valid tempo. All durations are bounded to 50–2000 ms, including synced values
at extreme tempos. Changing a sync division without timing also holds the old
duration until valid tempo returns; selecting a free time works immediately.

Two half-overlapping triangular windows play captured stereo history backwards.
Each read head keeps a fixed capture origin; duration changes crossfade between
two pairs over 20 ms rather than pitch-bending a moving delay. Rapid automation
finishes the current fade before taking the newest duration. The original wet
signal remains immediate; the reversed slices arrive later. The echo has a fixed
3.5 kHz one-pole low-pass, including in its feedback loop. Repeats maps to 0–75%
feedback; only the feedback contribution is bounded to ±4 to limit overload.
This is not an output limiter: echoes and positive Gain can still clip.

Duck senses the maximum absolute **original incoming** left/right sample, with
5 ms attack and 180 ms release, preserving stereo even with opposite polarity.
It attenuates only the added echo (not feedback, the immediate wet signal, or
the dry input). Echo Level, Repeats and Duck use 10 ms smoothing. Echo Level
Off returns to exact bypass after its fade. MAIN Mix still blends the entire
wet chain with the original dry input. No MIDI, external sidechain, pitch shift,
freeze, pad trigger or slice editor is involved.

The four parameters append at indices 8–11 (`reverse_time`, `reverse_repeats`,
`reverse_duck`, `reverse_level`). Old states loaded into an active echo and all
built-in programs restore Echo Level Off; new states save all four values.
History is preallocated in prepare (about 1.47 MiB at 48 kHz, 2.93 MiB at
96 kHz), cleared on reset, and never allocated in processing.

Native VST tests cover backward sample order/windowing against an independent
reference, immediate and dry paths, all 12 synced choices, stopped/no-PPQ use,
missing/invalid timing hold, tempo changes, duration bounds, stereo-linked duck,
feedback decay, reset, in-place/variable blocks and 44.1/48 kHz processing.
These validate supplied host data, not real MPC behavior. **Device checks still
required:** listen to phrase swells and time/level automation, verify tempo at
track/program inserts and stop/continue, drag/edit/focus/Q-Link behavior, save
and reload existing projects, and measure ARM CPU/headroom with long IRs.
Begin at low monitoring level. No hardware installation is performed by builds.

### Tremolo (1.4.0)

Open **TREM** on the third function key. Its two knobs use Screen mode Q-Links
13–14: **Rate** and **Depth**. MAIN, WAH, Program mode Q-Links and all six
MPC Sample assignments are unchanged. Rate is one stepped selector, not two
knobs or a hidden sync switch:

- **Free:** 0.25, 0.5, 0.75, 1, 1.5, 2, 3, 4, 6, 8, 12 and 16 Hz. These keep
  running regardless of playback, tempo, or playhead movement.
- **Beat sync:** 1/1, 1/2, 1/4, 1/8, 1/8T, 1/16, 1/16T and 1/32, labeled
  **Sync** in the value. T means triplet. A 1/4 cycle lasts one quarter note;
  1/1 is four quarter notes, independent of time signature (not always a bar).

Turn Depth up to pulse both stereo channels together without panning or
crossfeed. The sine-shaped gain moves from unity toward `1 - Depth/100`,
never boosts the signal, and reaches its brightest phase at each cycle's
song-position boundary. A 2 ms gain smoother softens automation, sync mode
changes and playhead jumps; it slightly rounds/phase-lags the pulse, so full
Depth approaches rather than holds mathematical silence. Depth zero returns
to exact bypass after a short fade. Mix on MAIN blends the original, unmodulated
dry signal with the entire wet path; Cab Direct still permits wah and tremolo.

Sync reads valid quarter-note position and tempo on **every audio block**,
then advances per sample. It follows reported starts, backward wraps, seeks
and tempo changes, rather than just matching BPM on an independent clock.
When stopped, missing transport/tempo/position or invalid timing data cause
sync to fade to bypass, keeping live monitoring audible. Playback resuming
relocks to the reported position; use an Hz speed to pulse while stopped.

Rate and Depth are appended at indices 6–7 (`trem_rate`, `trem_depth`). Older
projects, including Touch Wah 1.3.2 state loaded into an active tremolo, and
all built-in programs default Depth to Off. New state saves both controls.
The MPC Sample's six permanent knob assignments are already occupied: it
runs the effect, but **cannot edit tremolo**, which remains Off in factory programs.

**Verification and hardware gaps:** controlled native VST-host tests compare
audio with an independent per-sample cosine reference for all eight beat
divisions, nonzero and negative starting positions, tempo changes, backward
wraps, forward seeks, stop/resume and absent/invalid transport. They also check
free-running independence from transport and block size, stereo polarity,
Depth Off, dry/wet behavior, saved state and legacy loading. This verifies
responses to supplied transport data, not what real MPC firmware supplies.
Ordinary sequence loop PPQ behavior, seeks/continue timing, different insert
locations, within-block wraps/tempo changes, touch focus/drag/edit overlays,
CPU and listening remain unverified on hardware. If an event occurs inside
a block, the plugin cannot know before the host reports it; it corrects on
the next block carrying the changed position. No loop flags are assumed.

On the MPC, test a two-bar loop at 1/4 Sync and a triplet division, change
tempo, stop/continue, play from start, and locate to a non-beat position.
Repeat in track and program inserts, compare against a metronome, save/reload,
and check that Hz mode keeps pulsing while stopped. Start at low volume.

### Touch Wah

Open **WAH** on the second function key. Turn Sweep to 75, play softly and
then dig in, and adjust Sensitivity until harder notes open the filter more.
For bass, explore Sweep 75–100 for more pronounced movement. Turn it fully down for the original
cabinet-only sound. Mix on MAIN blends the untouched dry input with the whole
wah/cabinet path. Cab **Direct** still permits wah without convolution.

The WAH page uses the existing screw-corner faceplate and two pedal knobs,
mapped to Screen mode Q-Links 13–14. MAIN and Program mode Q-Links retain
their existing assignments. Drag, double-tap, Enter and focus behavior reuse
the same knob components as MAIN. A tiny nonzero Sweep displays **<1**, never
Off. No transport, MIDI or sequencer playback is needed.

A shared stereo-linked input envelope drives two independent resonant
low-pass filters, so stereo or opposite-polarity material does not cancel
the detector or mix channels together. The fixed voicing is 350 Hz–3 kHz,
Q 2.5, with 3 ms attack and 120 ms release. Sensitivity changes detector gain
from −6 to +42 dB. Sweep uses a squared response, reserving more travel for
75–100 while keeping lower settings restrained, and blends the stage in over its first five points;
changes are smoothed with a 5 ms time constant. The cutoff mapping is
precomputed outside processing; there are no per-sample transcendental calls.
There is no extra latency, compressor or limiter. Resonance can raise peaks:
leave headroom and evaluate the voicing and CPU use on your MPC.

Version 1.3.2 replaces 1.3.1's early-opening Sweep curve. With a fully driven
envelope, Sweep 75 now reaches about 1.17 kHz instead of 2.62 kHz; Sweep 100
still reaches 3 kHz. The final quarter covers 43.75% of logarithmic filter
travel instead of 6.25%. This is a control taper change, not an audio
compressor: lower active settings sound darker and existing projects may need
a higher Sweep setting. Sensitivity, resonance, maximum effect, Sweep Off
and the MAIN layout are unchanged from 1.3.1.

The new parameters are appended at indices 4 and 5. Old projects and all
three built-in programs load with the wah off; new state saves both controls.
The tests check the signal response, stereo handling, automation across
block sizes, bypass, presets and legacy saved state. Hardware touch behavior
and subjective guitar voicing still require on-device listening.

Tone displays its logarithmic knob position multiplied by 100, rounded to the
nearest integer. The midpoint (50) is about 1.41 kHz; only the display changes,
not the internal 100–20,000 Hz range, automation mapping, or saved state.
At the top of that range (Tone 100 / 20 kHz) the one-pole is bypassed, so Clean
is full bandwidth. Any lower Tone, including Warm and Dark, still uses the filter.

Programs: **Clean** (Tone 100), **Warm** (Tone 61 / 2,500 Hz), and **Dark**
(Tone 39 / 800 Hz), all fully wet with the first IR at 0 dB gain and Sweep Off. Positive
Gain can clip on loud inputs; this starter has no output limiter. DSP is
lightweight, but actual MPC CPU use and latency must be checked on hardware.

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
shortcuts. `make test` includes the Rust DSP tests and native VST parameter
display/preset/legacy-state regression check. Only the Zig toolchain and
native/ARM32/ARM64/all targets are integrated; native macOS/Windows builds have
not yet been verified.

## Install and test

Requires **MPC OS 3.10.1+** with Preferences → Enhancements (Beta) →
**Enable Enhancements** and **External Plugin Support** enabled. Copy the entire
`MPC Guitar Project - VST - MPC Guitar` folder into `VST2 Plugins` at the root of an MPC
drive, SD card, or USB drive, then select **External Plugins → MPC Guitar** in
an insert slot. Save your work first: third-party plugins run in-process,
can crash the MPC, and are not supported by inMusic. Test controls, presets,
CPU, and project save/reload before relying on it. If updating the skin, restart
the MPC; remove the plugin folder to uninstall.

When updating from a build with a different manufacturer name, back up your
MPC projects and remove the previous plugin folder from `VST2 Plugins` before
installing this one, so two copies with the same UID are not scanned. The UID
and parameters are unchanged, but existing projects may need the insert
reselected if the host also matches manufacturer information.

Also compatible with **MPC Sample Knob FX** (firmware **1.4.0+**): enable
MIDI Config → Dev Enhancements (Beta) → Custom Plug-In Support, then install
through the microSD card in SD Card Access mode. Knobs 1–3 are **Gain**, **Tone**,
and **Mix**; SHIFT + knobs 1–3 are **Cab**, **Sens** (Sensitivity), and **Sweep**.
The Sample has no plugin edit screen; these six parameters are on its knobs.
The added tremolo and reverse controls are not accessible there; Depth and
Echo Level default Off.

## Project layout

- `plugin.json` - manifest (name, manufacturer, uid). The `uid` must match the C++ `uniqueId`.
- `dsp/src/lib.rs` - Rust audio processing (partitioned convolution, IR
  resampling and preparation, tone, mix) and DSP tests.
- `dsp/src/fft.rs` - fixed-size, allocation-free FFT used by the convolver.
- `irs/` - factory impulse-response WAV files embedded into the plugin at build time.
- `Content/IRs/README.txt` - packaged into the plugin folder, where users add their own IRs.
- `dsp/Cargo.toml` and `dsp/Cargo.lock` - dependency-free Rust static library.
- `src/MPCGuitar.cpp` - SDK shell: parameters, presets, host callbacks, and IR
  housekeeping (embedded and user IR loading, per-rate preparation, memory,
  IR selection, saving the selected IR by name).
- `src/mpc_guitar_dsp.h` - C ABI shared with Rust; Rust state is an opaque block.
- `skins/TUI.json` - custom touchscreen layout, control bounds, and parameter bindings.
- `skins/Q-Links.json` - hardware knob mapping; independent of touchscreen positions.
- `skins/background.png` - 1280 × 628 faceplate image, without baked-in controls.
- `skins/knob_uni.png` and `skins/knob_bi.png` - 127-frame rotary strips, 152 × 152 per frame.
- `build/` - build output (the deployable `MPC Guitar Project - VST - MPC Guitar` folder lives here).
- `dist/` - zips produced by `package.py`.

### Editing the skin

The SDK copies `skins/` verbatim into the package's `Plugin Skins/` folder;
there is no generated `ui.json` layout. Edit the source files here, not their
copies in `build/`. The faceplate artwork was generated with Amp Painter;
the knob strips use the pinned SDK's MIT-licensed `make_ui_kit.py` renderer
(`render_knob(152, 127, theme, bipolar)`, accent `ff801e35`, track `ffb7a58b`).

In `TUI.json`, the MAIN tab's `componentsData` contains Gain, Tone, Mix, and
Cab. Each has explicit `x y width height` bounds and maps `Data` to
`Parameter 0`, `Parameter 1`, `Parameter 2`, or `Parameter 3`. Move these
bounds to reposition controls; move the corresponding unit caption too. Keep
`qlinkBoundsData` enclosing all four controls evenly (16 px on every side).
Coordinates are relative to the 1280 × 628 tab, not the whole MPC screen. Knob
film strips draw at native size, so changing their bounds alone does not resize
the artwork.

The `pedalBi` and `pedalUni` component definitions provide live names/values,
focus feedback, vertical touch dragging, and double-tap / Enter editors.
Keep their actions and handle remapping when changing their appearance.
Cab reuses `pedalUni`. It has no `replacementStrings` entry because its
choice list depends on the files in `irs/` at build time and in
`Content/IRs/` on the MPC, and an entry must list exactly as many strings as
the parameter has choices. Without one, the
MPC shows the plugin's own display text (the IR name), and the framework
rounds the knob's 0–1 position to the nearest choice. A `MenuOverlay` list needs
`replacementStrings`, so it cannot be used while users can add IRs.
**Preserve key order and the two consecutive `version` keys in each
KnobOverlay's data.** The firmware expects both; a normal JSON parse/write
round-trip discards the first and can break overlay loading.

Run `make package` after edits and restart the MPC after replacing the
installed folder. Host tests and package validation do not render the MPC UI;
check focus, dragging, double-tap / Enter editors, Q-Links, presets, and
save/reload on the hardware before relying on a new skin.

Keep UID `JGZ1`, parameter IDs, and parameter order stable after saving projects.
Append new parameters and update the UI, presets, and Knob FX mappings together.
Add your pedal processing in `dsp/src/lib.rs`; keep allocation, locks, logging,
file access, and panics off the audio thread. The `no_std` DSP uses fixed storage,
links no Rust allocator, and aborts instead of unwinding across the C interface.
The C++ shell allocates every buffer (sized by Rust's `*_floats` functions) in
the constructor or `prepare()`. Keep `STATE_BYTES` in `lib.rs` equal to
`MPC_GUITAR_DSP_STATE_BYTES`. Input and output audio buffers may alias;
preserve raw-pointer in-place processing.

## License and attribution

### Factory impulse responses

Cab choices 1–4 ("4x12 Selfish Gene", "4x12 Moonbow", "2x12 Red Spot",
"1x10 Beagle 2"): **IR: Darwin's Cat, darwinscat.com**, licensed under
CC BY 4.0 (<https://creativecommons.org/licenses/by/4.0/>). They are
distributed unmodified apart from their file names.

Cab choices 5–6 ("Brutal 01", "Brutal 03"): Jester's Brutal Pack by Jester
Dyne Productions (<https://jester-dyne-productions.com>), released under CC0.
Distributed unmodified apart from their file names.

Full credits, original file names, and licence text: `irs/CREDITS.md` and
`irs/LICENSE-darwinscat.txt` in the source repository.

### Code

Derived from the official inMusic MPC Plugin SDK effect template and framework.
The Rust tone filter and smoothing code are ported from that MIT-licensed template.
Touch Wah's TPT state-variable filter equations are ported from the SDK's
MIT-licensed `framework/dsp/svf.h` (Cytomic / Andy Simper).
No Steinberg SDK or proprietary MPC firmware code is included.

MIT License

Copyright (c) 2026 inMusic Brands, Inc.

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
