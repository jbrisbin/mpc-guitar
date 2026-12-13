# MPC Guitar sound quality

This is an audit of the DSP, plus an offline harness that measures it. Items 1–8 below are implemented. Plugin UID `JGZ1`, parameter order, and parameter IDs are unchanged. The audit sections are the measurements that motivated the work. Figures in the implemented tables were taken on this Intel Xeon with the same harness. Before figures for items 5–8 are the quick-win code (items 1–4). The cabinet block peak is the middle of five one-second passes, so one stalled block does not set it.

The chain, from `dsp/src/lib.rs`, is:

touch wah → split drive → cabinet convolution → gain → one-pole tone → tremolo → reverse echo → dry/wet mix.

CHAIN can place tremolo after the echo. Drive Off, Sweep Off, Depth Off and Echo Level Off are exact bypasses after a short fade. Tone 100 bypasses the low-pass; every lower Tone setting still uses it. The cabinet head and the dry/wet mix stay in the wet path.

## Run the harness

From the repository root:

```sh
cargo run --release --locked \
  --manifest-path "plugins/MPC Guitar/dsp/Cargo.toml" \
  --features harness --example measure -- \
  --out "plugins/MPC Guitar/build/measure"
```

`--di path/to/guitar.wav` renders that file (first 15 seconds, mixed to mono) through the first factory cabinet and through Drive 60. The example links the DSP with `--features harness` so it can use the standard library. The MPC static library is built without that feature; do not pass `--features harness` to `tools/build.py`, and do not point the example's `--target-dir` at `plugins/MPC Guitar/build/rust`.

Outputs:

| Path | Contents |
| --- | --- |
| `report.txt` | One measurement per line (`key`, tab, value) |
| `listen/*.wav` | 16-bit listening takes. Sections are separated by a short gap and the file is scaled to about −1 dBFS. The report line `listen.*` records the original peak. |
| `csv/*.csv` | Frequency responses, drive spectra, wah envelope, CPU |
| `plots/*.svg` | The same curves |

Signals are sines locked to an FFT bin, impulses, steps, noise, a Karplus-Strong pluck, and a three-note chord. Factory cabinets are read from `plugins/MPC Guitar/irs/`, truncated to 1 second the way `MPCGuitar.cpp` truncates them, then resampled and prepared through the real C API.

The audit numbers were measured on an Intel Xeon with flush-to-zero off (MXCSR `0x1fa0` at process start). They are not MPC CPU percentages. Ratios, levels, and spectra transfer; absolute nanoseconds do not. The plugin's arm32 build targets Cortex-A17 and the arm64 build targets Cortex-A55 (`tools/build.py`). The harness reads MXCSR before the first callback, so `host.ftz` in `report.txt` stays false even after the audio thread turns flushing on. `cpu.denormal_decay_over_cold` is the measurement that includes the callback.

## Implemented quick wins

| Item | Before | After |
| --- | --- | --- |
| 1. Denormal tail vs true silence | 24.2× | **1.01×** |
| 2. Gain 63% time at 44.1 / 48 / 96 kHz | 11.3 / 10.4 / 5.2 ms | **10.0 / 10.0 / 10.0 ms** |
| 3. Tone ramp vs per-sample update, 150 ms, 128-sample blocks | −47.7 dB | **−62.1 dB** |
| 3. Same ramp, 512-sample blocks | −35.1 dB | **−41.4 dB** |
| 3. One-second ramp, 128-sample blocks | −53.4 dB | **−76.3 dB** |
| 4. Tone 100 at 10 kHz, 48 kHz | −0.52 dB | **0.00 dB** |
| 4. Tone 100 at 15 kHz, 96 kHz | −1.62 dB | **0.00 dB** |
| 4. Tone 100 chord RMS vs dry | −0.07 dB | **0.00 dB** |

Warm (2.5 kHz) is still −2.972 dB at 2.5 kHz and Dark (800 Hz) is still −3.006 dB at 800 Hz, the same one-pole as the audit.

1. `prepare` and every `process` call set flush-to-zero and denormals-are-zero: MXCSR bits 15 and 6 on x86, FPCR.FZ / FPSCR.FZ (bit 24) on AArch64 and AArch32. Filter, envelope, and integrator state below 1e−15 is forced to zero.
2. Gain and Mix use `1 - exp(-t / 10 ms)` and snap when they are within 1e−7 of the target, so a held knob is exact.
3. A held Tone still uses one coefficient for the block, so it matches the old one-pole. While Tone is moving, the cutoff advances by the per-sample slope of the last two host values, which is what a block-rate sweep was already doing. A jump that does not continue that slope eases to the new cutoff over the block and does not run past it. The 512-sample figure only improves by 6 dB because the first block has no slope yet; after that the sweep matches a per-sample update, which is why the one-second ramp improves by 23 dB.
4. Tone at 20 kHz (the Tone 100 maximum) bypasses the one-pole at 44.1, 48, and 96 kHz. The filter state tracks the input so turning Tone down does not step.

## Implemented drive, routing, and cabinet

| Item | Before | After |
| --- | --- | --- |
| 5. Clipper DC vs driven RMS | −19.62 dB | **−150.68 dB** |
| 5. 80 Hz THD at 44.1 / 48 / 96 kHz | 0.081% / 0.097% / 0.097% | **0.081% / 0.097% / 0.097%** |
| 5. Crossover magnitude error, Blend 0 | 0.108 dB | **0.102 dB** |
| 6. Trem Position dip, Depth Off and Echo Level Off | min 0, under 95% for 19.00 ms | **min 0.50, under 95% for 0.00 ms** |
| 7. 1 s cabinet, 32-sample block median / peak | 2.60 µs / 63.66 µs | **13.60 µs / 27.78 µs** |
| 7. Peak / median, and 99th percentile | 24.53×, p99 51.00 µs | **2.04×, p99 17.72 µs** |
| 7. 1 s cabinet average | 438.5 ns/sample (2.11%) | **431.8 ns/sample (2.07%)** |
| 8. 6 kHz at 44.1 kHz, folded 5th at 14.1 kHz | −40.8 dB (22.6 dB below the fundamental) | **−62.4 dB (44.5 dB below)** |
| 8. Drive 100 CPU | 142.5 ns/sample (0.68%) | **239.1 ns/sample (1.15%)** |
| 8. Direct, every bypass | 88.8 ns/sample (0.43%) | **88.8 ns/sample (0.43%)** |
| 8. Drive 100 chord RMS vs dry | +7.31 dB | **+7.47 dB** |
| 8. Reported latency (`sanity.direct_peak_sample`) | 0 | **0** |

5. A one-pole high-pass at 15 Hz follows the downsampled clipper only. The clean low band never enters it. Drive Off still returns the input exactly and clears the oversampling state once the engage fade reaches zero.
6. Trem Position changes immediately when Echo Level has settled at 0, Depth is 0, and the tremolo gain is already 1. Repeats may stay at the factory default. A sounding echo still fades out for 10 ms, clears the reverse history, and fades back in.
7. IR partitions that do not need the spectrum still being recorded are multiplied across the 128 samples of the partition. The new spectrum, one multiply, and the FFT pair stay on the boundary, because the next tail sample is due on the next call. An IR change or a crossfade still computes the tail in one go, so the switch stays inside the existing 1e−4 test. An 8192-tap IR matches direct-form convolution to that tolerance. Average cost is unchanged. The median block rose because every block now does its share, and the peak fell from 64 µs to 28 µs.
8. The high band is halfband-upsampled, clipped with the same ADAA tanh at 2×, and halfband-downsampled. The 33-tap linear-phase halfband has a 16-sample delay at the base rate. While Drive is engaged, the clean low and clean high are delayed by those same 16 samples, so the crossover magnitude stays within 0.10 dB and the host-reported latency stays 0. Group delay at 250 Hz moved from 1.81 ms to 2.15 ms, which is that alignment on top of the crossover. Drive Off does not delay. The 2× path costs about 97 ns/sample on this Xeon (0.68% → 1.15% of 48 kHz realtime). A 1 second cabinet is still the expensive path, at 2.1%.

## What already holds up

- Mix at 0% is bit-exact dry at block sizes 1, 32, 128 and 512. Constant parameters are bit-exact across those block sizes (`sanity.*` in the report).
- Direct (no cabinet) latency is 0 samples. Cabinet onsets follow the IR itself.
- The 250 Hz crossover, with Drive just engaged and Blend at 0, stays within **0.10 dB** of Drive Off from 40 Hz to 12 kHz. Group delay at 250 Hz is **2.15 ms** while Drive is engaged. Lows at full drive stay clean: 80 Hz THD is **0.10%** at 48 kHz.
- Factory cabinets sit within **0.05 dB** of Direct across 80 Hz–8 kHz at 44.1, 48 and 96 kHz. The resampler rejects a 30 kHz image by **86 dB** and passes 1 kHz within **0.01 dB**.
- Reverse grain boundaries are smooth (step ratio **1.00**). Tremolo's cosine has no extra step (ratio **0.98–1.00**). Ducking a burst cuts the echo **20 dB** while the note is held.
- Wah, drive, tremolo and echo each return to an exact bypass. The wah uses a TPT state-variable filter, which is the stable choice under a moving cutoff.

## Gain, tone, mix

Before the quick wins, Gain and Mix smoothed with a fixed coefficient of `0.002` per sample. That is 499 samples at every rate:

| Rate | Measured 63% time |
| --- | --- |
| 44.1 kHz | 11.3 ms |
| 48 kHz | 10.4 ms |
| 96 kHz | 5.2 ms |

A static Gain or Mix ended in the same place. Automation at 96 kHz moved twice as fast as at 44.1 kHz. Both now use a 10 ms time constant; the after row is above.

Before the quick wins, Tone's coefficient was computed once per host block. Against a per-sample update, a 150 ms sweep of 400 Hz→4 kHz differed by:

| Host block | Difference |
| --- | --- |
| 128 samples | −48 dB |
| 512 samples | −35 dB |

The MPC's block size runs from 32 to 512 (`MPCGuitar.cpp` header comment). Those are the before figures. The after figures are in the table above. Gain automation at 128 samples was −48 dB and is unchanged, because Gain was already smoothed; it is now the same 10 ms at every rate.

Before the bypass, Tone 100 was still a one-pole. At 48 kHz:

| Frequency | Level |
| --- | --- |
| 5 kHz | −0.15 dB |
| 10 kHz | −0.52 dB |
| 15 kHz | −0.92 dB |

The same knob at 96 kHz is darker, because the one-pole sits closer to its analog curve: −0.83 dB at 10 kHz and **−1.62 dB** at 15 kHz. Warm (2.5 kHz) and Dark (800 Hz) land on their −3 dB points (−2.97 dB and −3.01 dB). The slope is 6 dB/octave, so Dark is −4 dB at 1 kHz and −16 dB at 5 kHz.

On the test chord, Tone 20 kHz direct is −0.07 dB RMS versus the dry chord. The first factory cabinet (the default sound) is −1.1 dB RMS. Gain +12 dB through that cabinet peaks at **+0.2 dBFS**. There is no output limiter (`lib.rs` 1133 writes the mix straight out).

## Touch Wah

`TouchWah::process` (`lib.rs` 163–201) is a stereo-linked peak envelope into two independent TPT low-passes, Q = 2.5 (`lib.rs` 186). Cutoff is looked up from a 129-point table built in `prepare` (`lib.rs` 147–152). Attack is 3 ms and release is 120 ms (`lib.rs` 144–145). Sweep, sensitivity and the dry/wet blend of the filter smooth at 5 ms.

With the envelope held open at Sweep 100, the response relative to bypass peaks at **+7.96 dB at 3 kHz**, which is `20·log10(2.5)`. From 100 Hz to 500 Hz the difference is under **+0.3 dB**: the body of the note stays at full level, and the vowel is the resonant bump plus the loss of highs (−11 dB at 6 kHz, −18 dB at 8 kHz). That is a resonant low-pass. A bandpass voicing would be a different effect and needs a new parameter that defaults to this curve, so existing projects keep it.

An 8 kHz probe over a DC step opened within the harness's 1 ms hop, in line with the 3 ms attack. Release reached 63% of the way back in **134 ms** (the coefficient is 120 ms; the rest is the log cutoff map and the 4 ms analysis window).

Sweep Off returns to the input exactly, and the filters keep running, so engaging Sweep does not click. That also means Sweep Off does not save CPU (see below).

## Drive

The crossover is a fixed 250 Hz Linkwitz-Riley pair of TPT Butterworth sections. Only the high band is soft-clipped, with first-order antiderivative anti-aliasing of `tanh`. Before items 5 and 8 there was no oversampling and no high-pass after the clipper. Blend and the engage fade are 10 ms. Drive Off is an exact bypass; the filters keep running so the engage is click-free. The numbers in this section are that earlier circuit.

| Test, Drive 100, Blend 100 | 44.1 kHz | 48 kHz | 96 kHz |
| --- | --- | --- | --- |
| 80 Hz THD, amplitude 0.3 | 0.08% | 0.10% | 0.10% |
| 1 kHz THD, amplitude 0.25 | 42.3% | 42.4% | 42.7% |
| 6 kHz THD, amplitude 0.25 | 24.3% | 29.1% | 27.6% |
| 6 kHz, Drive Off | 0 | 0 | 0 |
| 1 kHz, Blend 0 | 0 | 0 | 0 |

The 1 kHz figure is the grit: odd harmonics in the audible band. The sample-rate problem is a bright note. A 6 kHz sine at 44.1 kHz produces a component at **14.1 kHz, 23 dB below the fundamental** (`csv/drive_spectrum_44100.csv`). That is the 5th harmonic folded back from 30 kHz. At 96 kHz the same 5th harmonic is a real 30 kHz tone, and every non-harmonic bin is below −170 dB (`csv/drive_spectrum_96000.csv`). At 48 kHz the fold of the 5th lands on the 3rd harmonic (18 kHz), so it does not show up as its own bin; it inflates the 29% THD instead. ADAA is doing useful work — Drive Off is clean to the noise floor — and it does not replace oversampling for notes whose harmonics cross Nyquist.

The crossover sum itself is flat (0.11 dB, above). Turning Drive on, even at Blend 0, still replaces the dry path with that allpass: **1.81 ms** of group delay at 250 Hz. At Mix 100% that is a small smear around the split. At a partial Mix it combs with the dry signal.

An asymmetric 400 Hz tone (fundamental plus second harmonic) picks up DC at **−19.6 dB relative to the driven RMS**. Drive Off measures −189 dB. The highpass that feeds the clipper removes input DC; `tanh` of an asymmetric wave creates a new offset, and that offset is summed back with the clean lows (`lib.rs` 303–304). It is enough to thump.

Level compensation is anchored at amplitude 0.1 (`DRIVE_REFERENCE`, `lib.rs` 226). On the test chord (peak about −7 dBFS), Drive 40 matched the dry RMS (−0.1 dB) and lowered the peak. Drive 100 raised RMS by **+7.3 dB** while the peak fell 7 dB. Full drive is louder, not only grittier, on a medium pluck.

The feedback-style ±4 clamp is on the echo, not the drive. See Reverse.

Selectable drive models are specified in [drive-models.md](drive-models.md). The default model is this clipper, including the high-pass and 2× oversampling in items 5 and 8 once those land. That design appends two parameters. Items 5 and 8 still add none.

## Cabinets

`PARTITION` is 128. The first 128 taps are a direct FIR; the tail is overlap-save FFT convolution, so the cabinet adds no algorithmic latency (`lib.rs` 29–35, 531–617). An IR change waits for the next partition boundary and crossfades for `FADE_SAMPLES` = 512 samples (`lib.rs` 35, 581). Measured from the moment of the request to a settled output at 48 kHz: **663 samples, 13.8 ms**, which is the worst-case wait (up to 128 samples) plus the 512-sample fade. At 96 kHz the same 512 samples are 5.3 ms. The fade length is not a time constant.

IRs are hard-cut at 1.0 second of the file's own rate (`MPCGuitar.cpp` 72, 90–93) with no end fade, then resampled with a 16-zero-crossing Blackman sinc (`lib.rs` 729) and normalised to 0 dB average power from 80 Hz to 8 kHz (`lib.rs` 761–788, 828–832).

| Cabinet | File length | Cut at 1 s | Step at the cut, vs peak | Guitar-band gain vs Direct |
| --- | --- | --- | --- | --- |
| 4x12 Selfish Gene | 0.100 s | no | −120 dB (natural end) | +0.03 dB |
| 4x12 Moonbow | 0.100 s | no | −112 dB | +0.04 dB |
| 2x12 Red Spot | 0.100 s | no | −132 dB | +0.02 dB |
| 1x10 Beagle 2 | 0.100 s | no | −116 dB | +0.03 dB |
| Brutal 01 | 1.196 s | yes | **−73 dB** (the file's own step there is −88 dB) | +0.02 dB |
| Brutal 03 | 1.276 s | yes | **−80 dB** | +0.04 dB |

Normalisation is doing its job, including after resampling to 44.1 and 96 kHz (+0.03 and +0.04 dB on Selfish Gene). The factory cuts are quiet. A user IR that is still loud at 1.0 second gets a hard edge at that same code path; that is the case worth a short fade. Peaks of these impulse responses are −14 to −22 dBFS because the energy is spread out, not because a resonance was limited. Normalisation does not cap a narrow peak above 8 kHz or below 80 Hz, so a bass-heavy IR can still come out hot.

A 100 ms cabinet costs a little more than Direct. A 1 second cabinet is the expensive path (below). The FFT and the complex multiply are scalar.

## Tremolo

The gain is a raised cosine, `1 - depth/100` at the trough, smoothed with a 2 ms one-pole (`lib.rs` 1044, 1093–1096). Phase is rebuilt from the block start, so a free-running oscillator does not drift, and a seek is a 2 ms glide rather than a jump (`lib.rs` 1031–1042).

On a DC tone at Depth 100:

| Rate | Trough gain | Crest gain | Step vs an ideal cosine |
| --- | --- | --- | --- |
| 4 Hz | 0.00063 | 0.999 | 1.00 |
| 16 Hz | 0.0098 | 0.990 | 0.98 |

There is no click. At 16 Hz the trough is about −40 dB rather than silence, which matches the 2 ms smoother rounding a faster wave. Depth Off returns to unity exactly. Stopped sync forces depth to 0 in the shell (`MPCGuitar.cpp` 327), so a synced tremolo drops out when the host is not playing; free Hz rates keep running.

## Reverse echo

Two half-overlapped triangular windows read the history backwards (`lib.rs` 345). Window gain is 0 at the splice, and the measured step at those boundaries is the same as the steps everywhere else (ratio 1.00). Duration changes crossfade for 20 ms instead of bending pitch (`lib.rs` 431–449).

The echo is added on top of the dry wet signal. It is low-passed at 3.5 kHz, including in the feedback loop. Repeats map to at most 0.75 (`lib.rs` 1117). Ducking uses the original input, 5 ms attack and 180 ms release, and only scales the added echo (`lib.rs` 451, 459):

`duck_gain = 1 / (1 + 24 · duck · envelope)`

On a 300 ms burst, Duck 100 versus Duck 0 was **−20 dB** during the note and still **−10 dB** in the 550–900 ms window, so the bloom after the note is gradual. Feedback is not ducked, so a loud tail can still be stored while you play and appear as you let go. That is the current design.

The feedback contribution is hard-clipped at ±4 (`lib.rs` 457). A 0.8 sine at Gain +18 dB and Repeats 100 did not reach it: the echo peak scaled by 7.7× (18 dB is 7.9×) and tail THD stayed under 1%. The clamp is a backstop for hotter cabinets and higher gain, and when it does hit it will click, because it is a hard edge inside the loop.

Echo Level Off adds nothing to the output. The ring is still read and written on every sample.

## CHAIN and Trem Position

Before item 6, changing `trem_after` faded the wet path to zero over 10 ms, cleared the reverse history, swapped the order, and faded back up over 10 ms. Dry is not faded. Detectors keep their state. Item 6 skips that fade when tremolo and echo are both idle.

With Depth Off, Echo Level Off and Mix 100%, that earlier fade took a DC tone to **0** and held it under 95% of its level for **19.0 ms**. The clear is what makes the two orders safe to swap when an echo is still ringing; it is also what forced the mute. After item 6 the same idle case stays at 0.50.

## CPU

Per-sample cost at 48 kHz, block size 128, noise at amplitude 0.2, best of three, on this Xeon, from the original audit. "Percent" is percent of 48 kHz realtime on that CPU. Current Drive and cabinet figures are in the implemented table.

| Path | ns/sample | Percent of realtime |
| --- | --- | --- |
| Direct, every effect at its bypass | 93 | 0.45% |
| Sweep 100 | 87 | 0.42% |
| Drive 100 | 149 | 0.71% |
| Echo Level 70 | 89 | 0.43% |
| 100 ms cabinet | 127 | 0.61% |
| 1 s cabinet | 464 | 2.2% |

Sweep and Echo Level do not add cost, because the wah filters, the drive crossover and the reverse reader already run at bypass. Drive's `f64` `log`/`tanh` is the extra 0.3% on this host. A 1 second IR is about 5× Direct.

Before item 7, host blocks of 32 samples on a 1 second IR had a median of 2.6 µs and a maximum of **64 µs, 25× the median** (the original audit's single pass read 2.4 µs and 70 µs, 29×). The whole FFT tail ran on the partition boundary, so one block in four did the multiply. Average load and deadline misses are different problems; the spike is the one that drops audio. Item 7 spreads that multiply. The current figures are in the implemented table.

Silence from a zero state cost 107 ns/sample. The same silence after a single full-scale impulse, with Sweep and Drive engaged so the filters ring down, cost **2580 ns/sample, 24× cold**, with flush-to-zero off. After item 1 the same ratio is **1.01×**.

## Prioritized changes

Each item keeps UID `JGZ1` and the existing parameter IDs and order. None of them insert a parameter. Where the sound of a saved project would change even though the project still loads, that is called out. Choice parameters (`trem_rate`, `reverse_time`) store an index; new choices have to be appended, not inserted.

| # | Change | Audible benefit | CPU | How the harness checks it | Saved sound |
| --- | --- | --- | --- | --- | --- |
| 1 | **Done.** Flush denormals in `prepare` and `process`, and snap recursive state below 1e−15 | None. The tail after a note is no longer the slow state | 24.2× → **1.01×** versus true silence | `cpu.denormal_decay_over_cold` | Unchanged |
| 2 | **Done.** Gain and Mix are a 10 ms one-pole and snap within 1e−7 | The ride matches at 44.1 and 96 kHz. A held knob is exact | None | `smooth.gain_ms.*` are 10.0 ms | Static patches unchanged. Fast rides at 96 kHz are slower than before |
| 3 | **Done.** A moving Tone follows the per-sample slope of the last two host values. A jump eases across the block and stops on the new cutoff | Block-rate Tone moves no longer step the coefficient. A fixed Tone is the original one-pole | A coefficient update only while Tone is moving | 150 ms at 128 samples −47.7 → **−62.1 dB**; at 512 samples −35.1 → **−41.4 dB**; 1 s at 128 samples −53.4 → **−76.3 dB** | Fixed Tone unchanged. A sweep follows the knob instead of stepping |
| 4 | **Done.** The one-pole is bypassed at 20 kHz | Tone 100 is flat through 15 kHz at 44.1, 48, and 96 kHz | The one-pole is out of the chain at Tone 100 | `tone.mag_db.*.20000.*` is 0.00 dB. Warm −2.972 dB and Dark −3.006 dB are unchanged | **Tone 100 / Clean is slightly brighter.** Warm and Dark stay |
| 5 | **Done.** One-pole high-pass at 15 Hz on the clipper output only | The −19.6 dB offset is gone (−150.7 dB). Low notes stay in the clean band | One one-pole while Drive is on | `drive.dc_vs_rms_db` −19.62 → **−150.68**. 80 Hz THD stays 0.08–0.10%. `xover.dev_db_max` 0.102 dB | **Driven tones lose the thump.** Drive Off is untouched |
| 6 | **Done.** When Depth is off and the echo has settled at level 0, change Trem Position without the 10 ms mute. Keep the fade whenever echo or tremolo can still be heard | The 19 ms hole is gone on a dry chain. A sounding echo still fades | None | `route.below_95_ms` 19.00 → **0.00**, `route.min` 0.50. A live echo still dips below 0.05 in the unit test | **The switch itself changes** when both effects are idle. The saved order value does not |
| 7 | **Done.** Spread the tail multiply across the 128-sample partition. The new spectrum and the FFT stay on the boundary | Same cabinet, lower peak. 8192 taps still match direct form within 1e−4 | Average unchanged (439 → 432 ns/sample). Median block 2.60 → 13.60 µs | Peak/median 24.53 → **2.04**. Peak 63.66 → **27.78 µs**. p99 51.00 → **17.72 µs** | Unchanged. `PARTITION` is still 128, so cabinet latency stays 0 |
| 8 | **Done.** High-band tanh at 2× through a 33-tap linear-phase halfband. Clean bands take the same 16-sample delay while Drive is engaged, so the sum stays flat and the host latency stays 0 | The 14.1 kHz fold on a 6 kHz note at 44.1 kHz dropped 22 dB. Driven highs are less fizzy | Drive 142.5 → **239.1 ns/sample** (0.68% → 1.15% of this Xeon). Direct stayed 88.8 ns | 14.1 kHz bin −40.8 → **−62.4 dB**. 80 Hz THD unchanged. `sanity.direct_peak_sample` stays 0. Crossover error 0.102 dB | **Driven highs change** (less fizz). Engaged Drive shifts the wet path by 16 samples (group delay 1.81 → 2.15 ms). Drive Off does not |

### Later, and why they are not first

- **Drive loudness.** Full drive is +7.5 dB RMS on the test chord (+7.3 dB before the 2× clipper). Retuning `DRIVE_REFERENCE` changes the level of every saved Drive setting. Worth doing with a listening pass; the harness metrics are `level.drive40.rms_vs_dry_db` and `level.drive100.rms_vs_dry_db`.
- **Bandpass wah.** The measured low-pass is +8 dB at 3 kHz and flat through 500 Hz. A bandpass vowel is a new appended parameter that defaults to the current low-pass. Inserting it, or changing the existing curve, would rewrite every saved Sweep.
- **10 ms fade at the 1 second IR cut.** Factory Brutal tails are already −73 and −80 dB. The fade matters for a user IR that is still loud at the cut. Check `cab.*.cut_step_db`.
- **SIMD FFT and complex multiply.** Same cabinet, lower average CPU on NEON. Prove it with the cabinet null test. Independent of item 7.
- **Echo clamp.** Not reached by the +18 dB test. If a later test shows `reverse.tail_thd.18db` jump, replace the hard `clamp` with a soft curve. Until then it is a backstop.
- **Resampler, reverse window, tremolo shape.** The image rejection, grain-boundary ratio and tremolo step ratio are already where they should be.

### What would risk saved state

Do not rename or reorder `gain`, `tone`, `mix`, `ir`, `wah_sens`, `wah_sweep`, `trem_rate`, `trem_depth`, `reverse_time`, `reverse_repeats`, `reverse_duck`, `reverse_level`, `trem_position`, `drive`, `drive_blend`. Do not insert a choice into `trem_rate` or `reverse_time`; append it. Do not change UID `JGZ1`. Items 4, 5, 6 and 8 change audio for some saved settings and are marked in the table. None of them change the chunk layout. A later drive selector may append parameters after `drive_blend`; the rules for that are in [drive-models.md](drive-models.md). Items 5 and 8 still must not add a parameter.
