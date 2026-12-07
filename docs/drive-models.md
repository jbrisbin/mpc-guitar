# Selectable drive models

Design for a Cab-style drive selector on MPC Guitar (UID `JGZ1`). This document does not change the DSP. Implementation follows it in later pulls. Compression, EQ, reverb, chorus, and amp modeling stay in other plugins. Drive remains a pedal in front of the cabinet.

A concurrent change adds a one-pole high-pass near 15 Hz on the clipper output and runs the high-band clipper at 2× (sound-quality items 5 and 8). This design wraps that clipper. It does not retune it.

That change has landed. The halfband is a 33-tap linear-phase FIR. The cascade of up and down is a 16-sample delay at the base rate, and the clean bands are delayed by the same amount while Drive is engaged so the crossover still sums. Host-reported latency stays 0. Drive Off does not delay. Phase 1 calls that path for Soft + Lows Clean and does not replace the halfband. Lows Driven runs the same clipper on the full band and delays the dry signal by those 16 samples while Drive is on, so Blend stays aligned the way Clean already aligns the two bands. The design text below that says Blend 0 + Driven is the undelayed input was written before this delay existed. While Drive is off, Driven is still the undelayed input.

Phase 1, now implemented, publishes only Soft. Mid, Hard, Even, Scoop, and Fuzz are still the later phases.

## V1 list

Six models. The screen strings are original words, short enough for the MPC (about 12 characters). The classic-pedal names in the research section describe the sound each model is aiming at. They are not labels, and they are not a claim of a circuit copy.

| Index | Choice | One line |
| --- | --- | --- |
| 0 | Soft | Current highs-only tanh. Smooth odd-harmonic crunch, low band left clean when Lows is Clean. |
| 1 | Mid | Softer clip with a mid hump. Notes stay clear and sit forward. |
| 2 | Hard | Diode-to-ground clip into a dark low-pass. Compressed, with a hard edge. |
| 3 | Even | Biased asymmetric clip. Even harmonics, warm, still open. |
| 4 | Scoop | Two clip stages with a mid scoop between them. Thick and sustaining. |
| 5 | Fuzz | Asymmetric clip that shifts toward cutoff as the note decays. Sputter, and cleanup at low Drive. |

Soft is the algorithm that already ships, plus the 15 Hz high-pass and the 2× high-band oversampler once those land. Old projects load as Soft, Lows Clean, so they keep that sound.

Home voicing for listening and for the level-match numbers:

- Soft is measured with Lows **Clean** (the current split).
- Mid, Hard, Even, Scoop, and Fuzz are measured with Lows **Driven** (full band). That is the voicing the fixed EQ was written for.
- Clean Lows stays available on every model. It is the tight-chug variant, and it is the stored default, so a project that never saved the new parameter stays on the split.

## What the code does today

Chain, from `dsp/src/lib.rs`:

touch wah → drive → cabinet → wet gain → one-pole tone (bypassed at 20 kHz) → tremolo → reverse → dry/wet.

CHAIN can place tremolo after the echo. Drive sits after the wah and before the cabinet. Detectors keep reading the original input.

`Drive` (`lib.rs`, the `Drive` struct) is a fixed 250 Hz Linkwitz–Riley pair of TPT Butterworth state-variable filters. The low band is untouched. The high band is `tanh`, with first-order antiderivative anti-aliasing: the antiderivative is `log(cosh x)`, and the tiny-step fallback evaluates `tanh` at the midpoint when `|x − x_prev| < 1e-6`. Drive 0..100 is 0..40 dB of pre-gain (`drive * 0.4`). Makeup is `0.1 / tanh(gain * 0.1)` (`DRIVE_REFERENCE`). Blend mixes the clipped high band back toward the clean high band. Both bands then enter the cab. Drive, Blend, and the engage fade smooth at 10 ms. Drive 0 fades to an exact bypass. The crossover keeps running while bypassed so the engage does not click. There is no oversampling in the tree this design was read from. The measured cost of the `f64` `log`/`tanh` at Drive 100 is about +56 ns/sample on the audit Xeon (0.45% → 0.71% of 48 kHz realtime). A 1 second cabinet is 2.2% on that same host. Those are not MPC CPU percentages.

The shell (`MPCGuitar.cpp`) is the pattern a new choice has to follow.

Parameters are an index enum that matches `addParam` order. The id string is what projects save. The display name stays short. Types used today: `floatParam`, `logParam`, `choiceParam`, and `boolParam` is available. Cab is `choiceParam("ir", "Cab", names, defaultIndex)`. Index 0 is Direct and stays put. Factory IRs, then user IRs, follow. The widget is the same `pedalUni` knob as every other control: the picture sweeps, the value shows the choice string, and a double-tap or Enter opens the large knob editor. Cab is not a separate list widget. Q-Links map a hardware knob to a parameter index (`skins/Q-Links.json`). Screen-mode DRIVE is tab 5, Q-Link 13 → parameter 13 (`drive`), Q-Link 14 → parameter 14 (`drive_blend`). Q-Links 15 and 16 on that tab are free. Program-mode Q-Links and `plugin.json` `knobs` / `shiftKnobs` are Gain, Tone, Mix, and Cab / Sens / Sweep. The MPC Sample cannot see drive.

Chunks are `MPCP` records keyed by parameter id, not by index (`tools/test_plugin.py` builds them that way). The pinned SDK leaves absent keys at the current value. `guitarDispatcher` seeds every parameter that was added after the first release back to its safe default before `effSetChunk` runs, so an old project loaded onto a live plugin cannot keep a newer effect engaged. Drive is seeded to 0 and Blend to 100. Cab also stores a name in an `IRK1` extra-state blob, because that list changes between installs. A fixed choice list does not need a blob. Choice indexes are meaningful: sound-quality already says new `trem_rate` and `reverse_time` entries are appended, never inserted.

Factory programs are positional float arrays in `addProgram`. Clean, Warm, and Dark end at Drive 0, Blend 100.

`mpc_guitar_dsp_process` takes `drive` and `driveBlend` at the end of the C argument list. The Rust state is an opaque `STATE_BYTES` (16384) block. `size_of::<MpcGuitarDsp>()` is asserted against that constant in both languages. The audio thread does not allocate. The crate is `no_std` and links libm only.

## Architecture

One wrapper, six nonlinearities.

```
wah output
  → voice (model, lows, drive, blend)
      if Drive has faded out: input, exact
      if Lows is Clean:
          (low, high) = existing 250 Hz LR4
          wet = model(high)
          shaped = low + high + blend * (wet − high)
      if Lows is Driven:
          wet = model(input)
          shaped = input + blend * (wet − input)
      output = input + engaged * (shaped − input)
  → cabinet → …
```

`model(x)` is:

pre-EQ (fixed, per model) → 2× upsample → nonlinearity with ADAA-1 → 2× downsample → post-EQ (fixed, per model) → shared ~15 Hz one-pole high-pass → makeup gain.

Soft's pre-EQ and post-EQ are empty, so Soft + Lows Clean is the current split: LR4, tanh on the high band only, then the high-pass, then makeup, then the existing blend. The 2× halfband is the one from the oversampling change, including its "no added integer latency" constraint. Soft does not grow a second oversampler and does not gain a different crossover frequency.

The dry side of the blend is the signal before pre-EQ. Blend 0 and Lows Clean is the crossover sum, which is the allpass the plugin already has (about 0.11 dB flat, 1.81 ms group delay at 250 Hz). Blend 0 and Lows Driven is the input of the drive block, sample for sample. Blend 100 is the full model.

Drive 0 bypasses every model and both Lows settings. The crossover keeps running. Model EQ may keep running; the nonlinearity does not run once `engaged` has snapped to 0 (same NaN stale flag the ADAA state uses today).

### Why this shape

The families below split into three implementation styles.

**Static waveshaper plus pre/post EQ.** A Wiener–Hammerstein chain: linear filter, memoryless clip, linear filter. This is the right v1. The clip is closed form, ADAA-1 applies, the CPU is in the same class as today's `tanh`, and a bad coefficient blows a measurement rather than a Newton iteration. It misses gain-dependent frequency response (a feedback-diode stage gets brighter or darker as it clips) and it misses bias shift inside a transistor stage. The fixed EQ is chosen so the steady tone is in the right family. The missing memory is what Phase 4 is for, on the models where a listening pass says the static version is not enough.

**Wave digital filter or nodal DK, with a nonlinear solver.** Yeh and Smith (2008) show both for a diode clipper, a BJT stage, and a triode stage. A single diode to ground can be a few multiplies plus one Lambert-W / Wright-omega evaluation (Paiva, D'Angelo, Pakarinen, Välimäki 2012; D'Angelo, Gabrielli, Turchet 2019). A Fuzz Face is two transistors with a shared implicit loop. Holmes, Holters, and van Walstijn (2017) solve that circuit with damped Newton, on the order of 3.6 iterations per sample, at 8× oversampling, and still hear model-to-model differences between Ebers–Moll and Gummel–Poon. That cost is acceptable on a desktop. Here the cabinet FFT already spikes to 29× the median block cost (`cpu.cab_1s.block_max_over_median` in the sound-quality audit). An iteration count that depends on the input is a second spike of the same kind. V1 does not put a solver on the audio thread.

**Black box.** A neural amp or a profile (NAM, AIDA-X, and similar) is an amp, which this plugin is not, and the weights are large for an MPC-class core. Licenses on weights and runtimes vary. Out of scope.

V1 is the first style for every model. Fuzz adds one envelope so it can sputter. That envelope is a one-pole follower, the same kind of state as ducking, not a circuit solve.

### Shared nonlinearity, anti-aliasing, and the high-pass

Every model uses the same 2× up/down pair and the same ADAA-1 step the current clipper uses:

```
y = (F(x) − F(x_prev)) / (x − x_prev)    when |x − x_prev| ≥ 1e-6
y = f((x + x_prev) / 2)                  otherwise
```

`f` is the clip, `F` is an antiderivative. Parker, Zavalishin, and Le Bivic (DAFx 2016) derive it. Bilbao, Esqueda, Parker, and Välimäki (IEEE Signal Processing Letters, 2017) restate the first-order form and give the second- and third-order extensions. The second antiderivative of `tanh` is not elementary, so ADAA-2 on Soft means a lookup table. Some ADAA-2 implementations also delay by one sample. A one-sample delay on the high band only, with the low band undelayed, moves the crossover sum. Soft stays on ADAA-1, which is what ships, and on the 2× halfband from the oversampling change.

Hard clip has a closed-form first antiderivative (the saturator in Bilbao et al., their equation for `F1`). Use that, still at 2×. Raise a single model to 4× (the same halfband, twice) only if that model's 6 kHz alias gate fails. Soft's factor stays whatever the oversampling change shipped.

The ~15 Hz high-pass sits on every model's nonlinear output, after downsampling, before makeup. DC made by an asymmetric clip is near 0 Hz and survives a halfband. The high-pass is cheap there and matches item 5's placement (clipper output, before the sum with the clean lows). One cutoff for every model, the cutoff item 5 picks. Asymmetric models do not get a private DC path.

Makeup is algebraic, from the static curve, at amplitude `REF = 0.1`:

```
makeup = REF / f(gain_lin * REF)
```

with the usual guard when the denominator is tiny. It is smoothed with the existing 10 ms coefficient. There is no runtime loudness follower. Soft's formula stays `REF / tanh(gain_lin * REF)` and Soft's gain law stays `drive * 0.4` dB. Those two constants are the saved-sound contract.

A second trim, a constant decibel offset per model, is allowed after the chord measurement so Drive 40 sits near Soft. The offset is a coefficient in the model, smoothed as part of makeup, and it is 0 dB for Soft.

### Gain, tone, and level

Three musical jobs, mapped onto controls that already exist, plus the new Lows choice.

| Job | Control | Behavior |
| --- | --- | --- |
| Gain | Drive (parameter 13) | Pre-gain into that model's clip. 0 fades to exact bypass on every model. The decibel span depends on the model (table below). Soft's span stays 0..40 dB. |
| Tone | MAIN Tone (parameter 1) | The post-cab one-pole, unchanged, and the same for every model. Each model adds a fixed voicing in pre/post EQ. V1 does not add a drive tone knob. |
| Level | none | Algebraic makeup at amplitude 0.1, then the constant trim from the chord test. MAIN Gain stays the wet-path trim after the cabinet. |

Drive laws are starting points. Tune them until the chord gates pass. Do not change Soft's law to make another model fit.

| Model | Drive 0..100 | Clip `f` | Fixed voicing (the "tone") |
| --- | --- | --- | --- |
| Soft | 0..40 dB | `tanh` | none beyond the 250 Hz split and the shared high-pass |
| Mid | 0..28 dB | `atan` | high shelf about +12 dB at 720 Hz into the clip; one-pole low-pass near 3.4 kHz after it |
| Hard | 0..46 dB | saturator, threshold 1 | one-pole low-pass near 2.5 kHz after the clip |
| Even | 0..34 dB | `tanh(x + b) − tanh(b)`, `b` from 0.05 at Drive 0 to 0.40 at Drive 100 | no mid bump; the shared high-pass removes the bias |
| Scoop | 0..22 dB into each of two stages | `tanh` each stage | peaking cut about −10 dB near 1 kHz, Q about 0.7, between the stages; one-pole near 1.8 kHz after the second |
| Fuzz | 0..52 dB | asymmetric saturator, about +0.55 / −1.0 | input high-pass near 60 Hz; post low-pass near 2 kHz; envelope bias as below |

`atan` is the Mid clip because its saturation is slower than `tanh`, so the harmonics fall off earlier. That, plus the shelf, is what separates Mid from Soft. Antiderivative: `x·atan(x) − ½ ln(1 + x²)`. `atan` and `log` come from libm, same as today's `tanh`.

Even's antiderivative is `log(cosh(x + b)) − tanh(b)·x`. `b` follows the smoothed Drive value. The difference `tanh(x + b) − tanh(b)` is silent at zero, and the shared high-pass takes the rest of the offset.

Hard's antiderivative is the piecewise quadratic in Bilbao et al. No libm on the clip itself.

Scoop runs the 2× nonlinearity twice per sample. Both stages share the halfband only in the sense that each stage is up, clip, down. Do not upsample once and run both clips at 2× with the scoop also at 2× in v1: the scoop is a base-rate biquad between two downsampled stages, which keeps the halfband state machine identical to Soft's. If the alias gate fails on Scoop, oversample the pair as one block in a follow-up, and re-measure group delay.

Fuzz bias, per channel, on the drive-block input before the clip:

```
env += coeff * (|x| − env)     attack ~5 ms, release ~80 ms
depth = max(0, (drive − 60) / 40)   // 0 below Drive 60, 1 at Drive 100
bias = depth * 0.45 * (1 − clamp(env / 0.2, 0, 1))
u = gain_lin * x + bias
```

Quiet decays push the wave into one rail so the note sputters. Low Drive keeps `depth` at 0, so a light touch stays cleaner. This follows the input amplitude and the Drive knob. It does not model a Fuzz Face's input impedance, so rolling a guitar volume pot is only "cleanup" to the extent the level at the plugin drops. Say that in the plugin README when Fuzz ships. The follower state is per voice, cleared on `reset`, and left running while bypassed so engaging does not start from a zero envelope click.

### Level match

On the harness chord (peak about −7 dBFS):

- Drive 40, Blend 100, home Lows: each model's RMS within ±1.5 dB of Soft.
- Drive 100, Blend 100, home Lows: within ±2.5 dB of Soft. Full clip fills in harmonics and will not land on the same peak. The gate is RMS, the number sound-quality already publishes for Soft (`level.drive40.rms_vs_dry_db`, `level.drive100.rms_vs_dry_db`: Drive 40 was −0.1 dB vs dry, Drive 100 was +7.3 dB).

Adjust the constant trim, then the Drive span, in that order. Soft's trim stays 0 dB and Soft's span stays 0..40 dB. Matching Soft to dry at Drive 100 is a different change (sound-quality lists it under "later") and would move every saved Soft patch. This work does not do that.

### Switching

A change of model index or of Lows, while Drive is engaged, crossfades.

- Two voices. Each holds its own ADAA memory, oversampler memory, EQ state, fuzz envelope, and crossover integrators.
- The fade is a linear ramp of `ceil(0.010 * sample_rate)` samples, then the idle voice stops evaluating its nonlinearity. Ten milliseconds matches the engage fade and does not get shorter at 96 kHz the way the cabinet's 512-sample fade does.
- The ramp always heads at the latest requested pair. A third model is not queued. Scrubbing the knob skips intermediates.
- While Drive is fully bypassed the index swaps immediately. The output stays the input, so there is nothing to click.
- Crossover integrators on the active voice keep running through bypass, as today. Destination EQ that starts from zero is covered by the fade. The step gate below is the check. If a model fails it, tick that model's linear filters on every sample, including while it is idle. A few one-poles are cheap next to `tanh`. Leave the idle nonlinearity off.
- Lows Clean has about 1.81 ms of group delay at 250 Hz. Lows Driven does not. The fade is long enough to hide the splice. V1 does not add an allpass to line the two paths up.
- Both voices go through the same halfband design, so two Soft voices match in delay. Soft-Clean against Mid-Driven can still differ by the high-band group delay of the halfband. The fade is the splice. Do not add a delay line to the drive block: direct latency stays 0 samples (`sanity.direct_peak_sample`).

During the 10 ms both nonlinearities run. That is the CPU peak for the drive block. It ends when the ramp ends.

### Parameters, saved state, UI

Append. Existing indexes, ids, and UID stay.

| Index | Id | Name | Type | Default | Choices |
| --- | --- | --- | --- | --- | --- |
| 15 | `drive_model` | Model | choice | 0 | Soft, then the others as each phase appends them |
| 16 | `drive_lows` | Lows | choice | 0 | Clean, Driven |

The finished Model list is Soft, Mid, Hard, Even, Scoop, Fuzz, in that index order. Phase 1 publishes only Soft. Later phases append. A build does not offer a name whose clip is still a stub, because a saved index would point at the stub.

Requirements for the implementation that adds them:

- Append in `ParamIndex` and in `addParam`, in that order. Further models append to the Model choice list. Inserting a choice renumbers saved projects.
- `guitarDispatcher` seeds `drive_model` to 0 and `drive_lows` to 0 before the chunk is applied, next to the existing Drive and Blend seeds.
- Extend every `addProgram` array with `0.0, 0.0`. Clean, Warm, and Dark stay Drive Off, Soft, Clean.
- Pass `getInt` of both into `mpc_guitar_dsp_process` as two new arguments at the end. The harness `Params` default to 0, 0 so every existing scenario still measures Soft + Clean.
- No `IRK1`-style blob. The list is fixed in the binary.
- Leave `plugin.json` `knobs` and `shiftKnobs` on Gain, Tone, Mix, Cab, Sens, Sweep. Program-mode Q-Links stay as they are. The MPC Sample still cannot edit drive.
- Bump `plugin.json` `version` and `info_.version` together when this ships (1.8.1 / 1801 today). A docs-only change does not bump them.

DRIVE page. The tab already has two `pedalUni` knobs (Drive at `360 220 240 286`, Blend at `680 220 240 286`). REVERSE already fits four of those knobs at `100`, `380`, `660`, and `940`, all `220 240 286`. Use that row:

| Knob, left to right | Bounds x | Parameter | Q-Link on tab 5 |
| --- | --- | --- | --- |
| Drive | 100 | 13 | 13 (unchanged assignment) |
| Blend | 380 | 14 | 14 (unchanged assignment) |
| Model | 660 | 15 | 15 |
| Lows | 940 | 16 | 16 |

Q-Link 13 and 14 keep moving Drive and Blend. Model and Lows are the two knobs that tab did not have. Same `pedalUni` widget as Cab: the value string is the choice name, double-tap or Enter opens the existing editor. Choice parameters already format themselves (`"Before echo"`, `"2 Hz"` in the host tests), so Model and Lows do not need `formatValue`.

Hints under the new knobs, static text, same style as the existing Drive hint: Model gets `PICK A CLIP`, Lows gets `CLEAN = TIGHT LOWS`. The page subtitle is static and currently says the split is the whole effect. Replace it with a line that stays true for every model, for example `MODEL, THEN DRIVE. OFF BYPASSES.`

CHAIN. The drive card shows `WithPrefix[Drive ]/Parameter 13` and a fixed sentence that says the stage clips only the highs. Add a value bound to Parameter 15 so the card shows the model name, and retarget the explanation to a sentence that is true for Soft and for the others: the model picks the clip, Lows Clean keeps the low band clean, Off bypasses. Leave the card's `handleName` fields intact. The 1.6.1 skin fix exists because a missing `handleName` drops the page.

`Q-Links.json` tab 5: set Q-Link 15 to 15 and Q-Link 16 to 16. Other tabs stay.

## Research

### Soft clip in a feedback loop (Tube Screamer family)

Character. Mid-forward, compressed, still dynamic. Bass is clipped less than the mids. The clip is round rather than fizzing.

Circuit. A non-inverting op-amp with a diode pair in the feedback loop, an RC in that loop that cuts gain below about 720 Hz, and a passive low-pass after the clip (also near 720 Hz) plus a tone pot that opens the top back up. ElectroSmash's TS808 analysis walks the blocks: https://www.electrosmash.com/tube-screamer-analysis. Diodes in feedback reduce the closed-loop gain as they conduct, so the knee is soft. Diodes to ground, after a high-gain op-amp, are the hard knee. ElectroSmash's DS-1 analysis draws that distinction and names the RAT and the MXR Distortion+ on the hard side: https://www.electrosmash.com/boss-ds1-analysis.

Algorithm for v1. Pre shelf, `atan`, post low-pass. That is a static stand-in for the frequency-selective clip. It does not move its cutoff with the instantaneous gain. Yeh and Smith (2008) show what the memoryful version costs, and why v1 stops at the static map: https://ccrma.stanford.edu/~dtyeh/papers/yeh08_dafx_sim.pdf.

Aliasing. `atan` at 2× with ADAA-1. Same halfband as Soft.

CPU. One transcendental pair per channel per 2× sample (`atan` and `log`), plus two one-pole-class filters. Same order as today's Drive path after the 2× change.

### Hard clip to ground (RAT, DS-1, Distortion+ family)

Character. More gain, a harder corner, a darker filter after the clip, compressed chords.

Circuit. Op-amp gain, then anti-parallel diodes to ground. The RAT's tone control is a passive low-pass after that clip. The op-amp's own compensation rolls off the top as gain goes up (ElectroSmash's RAT notes, via the DS-1 comparison above). The DS-1 uses the same shunt diodes and then a mid-scoop tone stage, which is Scoop's territory. One v1 model covers the shunt-diode clip. The scoop is a separate model so the two do not collapse into one knob.

Algorithm for v1. High gain into the Bilbao saturator, then a one-pole low-pass near 2.5 kHz as a fixed "filter at noon". A later swap of the saturator for the memoryless diode law (Wright omega, D'Angelo et al. 2019) can stay inside this index if a listening pass wants a softer knee. That swap is a coefficient change, not a new choice. The dynamic RC diode clipper is a different, memoryful circuit and waits.

The published diode solution is a Wright-omega evaluation: on the order of a handful of multiplies plus one `ω` (D'Angelo, Gabrielli, Turchet, DAFx 2019, https://dafx.de/paper-archive/2019/DAFx2019_paper_5.pdf). Paiva, D'Angelo, Pakarinen, and Välimäki give a WDF op-amp and a Lambert-W diode that run in real time at a handful of operations plus a short table (IEEE TCAS-II, 2012, https://doi.org/10.1109/TCSII.2012.2213358). Both are cheap enough for a later Hard. They are not required to hear the difference between Hard and Soft.

Aliasing. A hard corner has a slow harmonic rolloff (about 1/n). ADAA-1 plus 2× is the starting point. This is the model most likely to need 4×. The gate is below.

CPU. The saturator is piecewise arithmetic, no libm. Cheaper than Soft. A Wright-omega Hard is about one transcendental per 2× sample, back in Soft's class.

### Asymmetric and triode-like

Character. Even harmonics, a warmer edge, touch that changes as the wave leans to one side. This is a clip, not an amp. The plugin README already tells the player to put an amp in front.

Circuit. A triode stage is a biased nonlinearity plus coupling capacitors. Pakarinen and Yeh review the digital approaches (Computer Music Journal 33(2), 2009, https://www.effectrode.com/wp-content/uploads/2018/08/a_review_of_digital_techniques_for_modeling_guitar_amplifiers.pdf). Yeh and Smith (2008, link above) also give a triode stage and note that published tube curves are awkward to solve: kinks in the fits make Newton unhappy. That is a second reason the v1 even-harmonic model is a biased `tanh` and not a triode table.

Algorithm for v1. `tanh(x + b) − tanh(b)` with `b` following Drive, shared high-pass after it. Bias grows with Drive so low Drive stays nearly odd (close to Soft, distinguished by the lower gain span and by full-band home voicing) and high Drive leans.

Aliasing. Same ADAA-1 `log(cosh)` path as Soft, argument shifted by `b`. 2×.

CPU. Same class as Soft.

### Big Muff family (Scoop)

Character. Long sustain, a hole in the mids, a dark top, two stages of clip so the note holds.

Circuit. ElectroSmash's Big Muff Pi analysis (https://www.electrosmash.com/big-muff-pi-analysis): input booster, two clipping stages, a passive tone network, output booster. Each clip stage is band-limited by a coupling cap and a Miller cap, with the top rolling off near 1 kHz. The tone control blends a low-pass and a high-pass and scoops the mids. Silicon, so it is stable and loud, unlike a germanium fuzz.

Algorithm for v1. Two `tanh` stages, a peaking cut near 1 kHz between them, a low-pass near 1.8 kHz after. The tone pot is fixed at a scooped noon. A real Muff tone control sweeps that blend. V1's fixed scoop is the sound; a sweep is the Phase 4 knob.

Aliasing. Two clips, so twice the harmonic generation. 2× and ADAA-1 on each stage. Watch the 6 kHz gate.

CPU. About two Soft nonlinearities, plus one biquad. The most expensive v1 model, and still a fixed cost. The 1 second cabinet remains the large term if this stays under the CPU gate.

### Fuzz Face family (Fuzz)

Character. Asymmetric, gated, sensitive to level. Small signals clip on one side first. Big signals clip on both. Decays sputter as the stage starves.

Circuit. Two transistors, misbiased on purpose. ElectroSmash (https://www.electrosmash.com/fuzz-face) measures the collector near −1.6 V against a −4.5 V midpoint, which is the asymmetry, and shows the small-signal one-sided clip versus the large-signal two-sided clip. Holmes, Holters, and van Walstijn (DAFx 2017, https://www.dafx.de/paper-archive/2017/papers/DAFx17_paper_28.pdf) put Ebers–Moll and Gummel–Poon models in a Fuzz Face and a Rangemaster and solve them with Newton. Companion audio: https://bholmesqub.github.io/DAFx17/. A WDF take with an R-type adaptor at the root is written up as a CCRMA project, and it points at the multi-nonlinearity WDF literature: https://ccrma.stanford.edu/wiki/Wave_Digital_Filters_applied_to_the_Dunlop_%22Fuzz_Face%22_Distortion_Circuit. Holmes and van Walstijn (DAFx 2015) show the same class of solver on a Rangemaster and on an asymmetric diode clipper, and they say an unbounded Newton step is the thing that blows the real-time budget: https://www.dafx.de/paper-archive/2015/DAFx-15_submission_18.pdf.

Algorithm for v1. The envelope bias in the architecture section, into an asymmetric saturator, with a 60 Hz input high-pass and a 2 kHz post low-pass. That gets one-sided decay and level cleanup. It does not get transistor input impedance, leakage that depends on the germanium part, or the way two stages bias each other. Those are the Phase 4 circuit, and only if the behavioral Fuzz fails a listening pass.

Aliasing. Same saturator path as Hard. 2×, ADAA-1. The envelope is band-limited by its own 5 / 80 ms coefficients, so it is not the alias source.

CPU. Piecewise clip plus one follower. Near Hard, not near a Newton loop.

### Bit crush and sample-rate crush

Character. Digital steps. The aliasing is the effect.

Algorithm. Quantize, or hold samples. A few arithmetic operations. ADAA and 2× oversampling fight the effect, so a crush model would have to skip both and skip the shared high-pass story.

Left out of v1. The request is overdrive, distortion, and fuzz. Crush is a different family, and running it through the shared anti-alias path would erase it. It can be appended later as another choice index if it is still wanted. It must not be index 0..5.

### The current split

Character. Palm mutes stay tight, chords crunch. That is the 250 Hz Linkwitz–Riley split, not the `tanh`. Putting the split on a choice (Lows) lets every new model have that tight-low behavior, and lets Soft be full-band when someone asks.

The split is two TPT Butterworth sections per band, coefficients from Zavalishin's topology-preserving transform (The Art of VA Filter Design, rev. 2.1.2, https://www.discodsp.net/VAFilterDesign_2.1.2.pdf). The code already uses that SVF for the wah and the crossover. Reuse it for the new one-poles and the scoop biquad. New filter code follows that structure so a moving coefficient, if Phase 4 adds a tone knob, stays stable.

Measured behavior to preserve on Soft + Clean, from `docs/sound-quality.md`:

- Blend 0, Drive just on: within about 0.11 dB of bypass from 40 Hz to 12 kHz, about 1.81 ms group delay at 250 Hz.
- 80 Hz at full drive: THD about 0.10%.
- 1 kHz at full drive: THD about 42%.
- 6 kHz at 44.1 kHz, before oversampling: a folded component at 14.1 kHz, 23 dB down. Item 8's bar is 20 dB or more of improvement. Soft inherits that bar.
- Asymmetric 400 Hz, before the high-pass: DC about −20 dB versus the driven RMS. Item 5's bar is under −60 dB. Every model inherits that bar.

### Oversampling

Item 8 already chooses a minimum-phase or IIR halfband so the drive block does not add integer latency. A linear-phase FIR halfband would delay the high band against the low band and against the dry mix. Keep the halfband the other change lands.

Laurent de Soras's HIIR library is a polyphase IIR 2× design with NEON kernels, licensed under the WTFPL (https://ldesoras.fr/prod.html, source header at https://github.com/unevens/hiir/blob/master/PolyphaseIir2Designer.h). It is a reference for the coefficient design. It is not a dependency. The plugin crate does not take a C++ library, and the oversampling change owns the kernel. This design uses that kernel as-is.

### Licenses

The repo is Apache-2.0 (`LICENSE`). New DSP is written in this crate, from the papers, so it stays under that license. `no_std`, no new crates, libm only.

Safe to read, and safe to reimplement from the text:

- Parker, Zavalishin, Le Bivic, "Reducing the Aliasing of Nonlinear Waveshaping Using Continuous-Time Convolution," DAFx 2016. https://www.dafx.de/paper-archive/2016/dafxpapers/20-DAFx-16_paper_41-PN.pdf
- Bilbao, Esqueda, Parker, Välimäki, "Antiderivative Antialiasing for Memoryless Nonlinearities," IEEE Signal Processing Letters 24(7), 2017. https://doi.org/10.1109/LSP.2017.2675541 and the Aalto PDF https://aaltodoc.aalto.fi/server/api/core/bitstreams/87839e85-c165-4bd9-aeed-7c96ff64026a/content
- Chowdhury's practical notes on the first-order formula: https://ccrma.stanford.edu/~jatin/Notebooks/adaa.html
- Yeh and Smith, DAFx 2008, link above.
- Pakarinen and Yeh, CMJ 2009, link above.
- Holmes and van Walstijn, DAFx 2015, and Holmes, Holters, and van Walstijn, DAFx 2017, links above.
- D'Angelo, Gabrielli, Turchet, DAFx 2019, link above. The paper publishes the omega approximation. Reimplement from the paper. The C header linked from https://dangelo.audio/dafx19-omega has its own license; read it before copying the header.
- Zavalishin, rev. 2.1.2, link above. The book allows full-copy redistribution. Quoting a coefficient recipe into this crate is fine. Vendoring the PDF is not useful.

Copying source needs a second look:

- `jatinchowdhury18/ADAA` is BSD-3-Clause (https://github.com/jatinchowdhury18/ADAA). `chowdsp_wdf` is BSD-3-Clause (https://github.com/Chowdhury-DSP/chowdsp_wdf). BSD-3 code can sit beside Apache-2.0 only with its license notice kept, on those files. Prefer a clean-room Rust clip over vendoring either one. The diode models in `chowdsp_wdf` use Stefano D'Angelo's Wright-omega approximation and attribute it as MIT.
- DaisySP is MIT (https://github.com/electro-smith/DaisySP) and its overdrive is a `tanh` with a drive control. Useful to read. It is C++ and does not belong in this crate.
- HIIR is WTFPL, as above. Read it for the halfband structure. Do not link it.

Do not copy, and do not translate line by line:

- `chowdsp_waveshapers` is GPL-3, including `ADAATanhClipper` and `ADAAHardClipper` (https://github.com/Chowdhury-DSP/chowdsp_utils).
- BYOD is GPL-3 (https://github.com/Chowdhury-DSP/BYOD).
- Guitarix and Caps are GPL. Surge XT is GPL-3.

Algorithms are not copyrighted. Source text is. The implementation writes the clips from the formulas in this document and the papers, in Rust, next to the existing `log_cosh`.

### CPU budget

Audit host, 48 kHz, block 128, from `docs/sound-quality.md`. "Percent" is percent of 48 kHz realtime on that Xeon, not on the MPC.

| Path | ns/sample | Percent |
| --- | --- | --- |
| Everything bypassed, Direct | 93 | 0.45% |
| Drive 100, today's 1× ADAA `tanh` | 149 | 0.71% |
| 1 s cabinet | 464 | 2.2% |

The arm32 build targets Cortex-A17 and the arm64 build targets Cortex-A55 (`tools/build.py`). Both are in-order-class cores. Scalar `f64` libm is the sensitive cost. NEON does not make `tanh` free.

Estimates, same Xeon method, for planning only. The harness replaces them with measurements before a model is called done.

| Path | Estimate against today's Drive 100 |
| --- | --- |
| Soft after 2× and the high-pass | About 1.5–2× the current drive-block cost. The nonlinearity runs twice, plus a short halfband. Still under the 1 s cabinet. |
| Mid, Even | About Soft. One libm clip. |
| Hard, Fuzz | Under Soft. Piecewise clip, plus one follower on Fuzz. |
| Scoop | About two Soft clips. |
| Fade, 10 ms | Two of the selected model, then back to one. |

Gates, checked on the harness, not by the estimates:

- Each model at Drive 100, home Lows, under 3× the `cpu.drive` row measured for today's Drive 100 on that run.
- The fade peak under 5× that row.
- A model that misses the gate gets an `f32` rational in place of libm, or loses a stage. It does not get a solver.

Absolute nanoseconds do not transfer to the MPC. The ratios do, which is the rule the sound-quality doc already uses. Confirm the heaviest model on device with a 1 second user IR, because the FFT spike and the drive fade can land in the same block.

## Test plan

The harness is the one in `docs/sound-quality.md`:

```sh
cargo run --release --locked \
  --manifest-path "plugins/MPC Guitar/dsp/Cargo.toml" \
  --features harness --example measure -- \
  --out "plugins/MPC Guitar/build/measure"
```

Do not pass `--features harness` to `tools/build.py`, and do not point the example's target dir at `plugins/MPC Guitar/build/rust`.

Existing drive rows stay, and they stay on the default arguments, which are Soft + Clean. After the high-pass and the 2× change, those rows move the way items 5 and 8 already describe (`drive.dc_vs_rms_db` under −60, the 14 kHz fold down by 20 dB or more, low-band THD under 0.2%). This work adds rows. It does not loosen the old ones.

New report keys, each model id in `soft mid hard even scoop fuzz`, rates 44100, 48000, 96000 where a spectrum is involved:

| Key | Gate |
| --- | --- |
| `drive.model.soft.null_db` | Null of Soft + Clean + Blend 100 against the unwrapped clipper (the function items 5 and 8 leave behind). At or below −120 dB, or bit-exact if it is the same function. |
| `drive.model.<id>.thd.low.<rate>` | Soft + Clean, 80 Hz, amplitude 0.3, Drive 100: under 0.2%. Other models at home Lows: record the number, no low-band purity gate, because full-band clip is the point. |
| `drive.model.<id>.thd.1k.<rate>` | Record it. Soft should stay in the same region as today's ~42% once 2× has landed. Mid's 1 kHz THD should sit below Hard's, as a character check rather than a tight tolerance. |
| `drive.model.<id>.alias_db.6k.<rate>` | 6 kHz sine, amplitude 0.25, Drive 100, Blend 100. At 44.1 kHz the strongest non-harmonic bin is at least 20 dB below today's pre-oversampling −23 dB fold for Soft (target ≤ −43 dB), and ≤ −40 dB for every other model. A bin that is a real harmonic is not a failure. Write the bin frequency beside it, the way `drive.alias_hz` already does. |
| `drive.model.<id>.dc_vs_rms_db` | Under −60 on the asymmetric 400 Hz tone, every model, home Lows. |
| `drive.model.<id>.rms40_vs_soft_db` | Drive 40, Blend 100, home Lows, harness chord. Within ±1.5 dB. |
| `drive.model.<id>.rms100_vs_soft_db` | Drive 100, same setup. Within ±2.5 dB. |
| `drive.xover.dev_db_max` | Existing key. Stays ≤ 0.2 dB for Soft + Clean, Blend 0, Drive just engaged. Add `drive.xover.driven_dev_db_max` for Lows Driven, Blend 0: that path is the input, so the deviation from bypass is 0. |
| `drive.switch.step_db` | Steady 0.25 sine at 1 kHz. Step between Soft/Clean and Hard/Driven, and between adjacent models. Peak sample-to-sample ratio no worse than the Drive-off engage fade on the same sine, plus 6 dB. |
| `drive.switch.settled_null_db` | After the ramp, the output matches a fresh render of the destination model. At or below −90 dB. |
| `cpu.drive.<id>` | The gates in the CPU section. |
| `sanity.direct_peak_sample` | Stays 0. Drive must not add integer latency. |
| `sanity` block-size rows | Constant parameters stay bit-exact across block sizes 1, 32, 128, 512, for Soft and for one other model (Hard). |

Also:

- Drive 0, every model, both Lows settings: bit-exact bypass after the engage fade, same test shape as `drive_clips_only_the_upper_band_and_off_returns_to_exact_bypass`.
- A model change while Drive is 0: output stays the input, sample for sample.
- Legacy chunks in `tools/test_plugin.py`. A chunk that contains `drive` and `drive_blend` and no model key loads as Soft and Clean even if the live plugin was on Fuzz and Driven. A 1.5.0-shaped chunk still loads Drive Off, Blend 100, Soft, Clean. Assert the choice strings `"Soft"` and `"Clean"`.
- Factory programs report those same strings.
- Listening wavs. Extend the drive listen file with one section per model at Drive 60, home Lows, plus one Hard + Clean section so the wrapper is audible. Keep the short gap and the −1 dBFS scale the harness already uses.
- `--di`, when a file is passed, renders each model for the first 15 seconds through the first factory cab at Drive 60. The example still runs with no DI file.

Device, after the implementation builds: all six function keys, Q-Links 13–16 on DRIVE, double-tap editors for Model and Lows, project save and reload of each model, and CPU with Fuzz or Scoop engaged into a 1 second IR. The host simulator does not cover firmware text or touch.

## Phased plan

Sizes are how much code and review each phase is. They are not a calendar.

### Phase 1 — selector around the current clipper

One pull. The compatibility review.

- Append `drive_model` and `drive_lows`, seed them, extend programs, extend the C ABI at the end, default the harness to 0, 0.
- Extract the Lows wrapper and the two-voice fade. The only nonlinearity is Soft, and Soft calls the clipper items 5 and 8 produce. If those have not merged, Phase 1's Soft is the clipper that is on main, and the high-pass / 2× pull edits that same function rather than adding a parallel one.
- Skin, Q-Links, CHAIN label.
- Tests: legacy chunks, Soft null, bypass, switch step, `xover` rows.
- No new audible behavior on a project that does not touch the new knobs.

This phase touches the most files and the least math. The risk is a missed seed or a program array that is one entry short, which is what the chunk tests are there to catch.

### Phase 2 — Mid, Hard, Even

One pull. Three static clips, their fixed EQ, makeup, and trims.

- No new parameters. New choice strings are already in the Phase 1 list, so this pull must not reorder them. Shipping Phase 1 with all six names visible means Mid, Hard, and Even should already sound different from Soft before Phase 1 merges, or Phase 1 ships only the Soft choice and Phase 2 appends. Prefer the second: Phase 1's choice list is `{Soft}` only, and Phase 2 appends Mid, Hard, Even. A project saved on Phase 1 stores index 0 and stays Soft. Do not publish a build whose Model knob selects a stub.
- Harness rows and listen sections for the three.
- The work in this phase is the listening pass against the gates, not the scaffolding.

### Phase 3 — Scoop and Fuzz

One pull. Appends Scoop and Fuzz to the choice list.

- Second clip stage, scoop biquad, fuzz envelope.
- DC, alias, switch, and CPU gates on both. Fuzz is the one most likely to click on engage if the envelope starts at zero; the step test covers engage as well as model changes.
- This completes the v1 list.

### Later, each its own pull

- `drive_tone`, appended after `drive_lows`, id `drive_tone`, default at the detent that reproduces the fixed voicing. Until that exists, the fixed EQ is the tone. A project saved before the knob loads at the detent and does not move.
- 4× for a model that misses the alias gate. Soft's factor stays on the item 8 choice.
- Memoryless Wright-omega diode inside Hard, if the saturator listens too sharp. Same index.
- A real Fuzz Face solve, only if behavioral Fuzz is not enough on guitar. Budget a hard iteration cap, measure the block-max / median ratio the way the cabinet spike was measured, and keep it off the Soft path.
- Bit crush, as a new trailing choice, skipping ADAA and 2×, if it is still wanted after v1.

Out of this design: amp models, neural profiles, compressor, EQ, reverb, chorus, a drive Level knob that duplicates MAIN Gain, and any edit to Soft's 0..40 dB law or to `DRIVE_REFERENCE`.

## Merge rule with the high-pass and the 2× clipper

One clipper function. The high-pass and the halfband are edited there. The selector calls that function for Soft. Whichever pull lands second rebases onto the first. The Soft + Clean null is the check that the rebase did not fork the sound. This document does not choose the high-pass coefficient or the halfband coefficients. Item 5 and item 8 do.
