//! One pass over every effect. Numbers come from the real C API; the only
//! processing added here is analysis and file output.

use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::Instant;

use mpc_guitar_dsp::{
    mpc_guitar_dsp_state_bytes, mpc_guitar_ir_resample, mpc_guitar_ir_resampled_frames,
};

use crate::analyze::{self, db10, db20};
use crate::engine::{Engine, Params};
use crate::plot::{self, Series};
use crate::signals::{self, WavFile};
use crate::wavio;

pub struct Report {
    pub entries: Vec<(String, String)>,
    pub failed: bool,
}

impl Report {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            failed: false,
        }
    }

    fn add(&mut self, key: &str, value: impl std::fmt::Display) {
        self.entries.push((key.to_string(), value.to_string()));
    }

    fn fail(&mut self, key: &str, value: impl std::fmt::Display) {
        self.failed = true;
        self.add(key, value);
    }
}

struct Factory {
    name: String,
    slug: String,
    rate: f32,
    full: Vec<f32>,
    used: Vec<f32>,
}

pub fn run(out: &Path, irs_dir: &Path, di: Option<&Path>) -> Report {
    let mut report = Report::new();
    let listen = out.join("listen");
    let csv = out.join("csv");
    let plots = out.join("plots");
    for dir in [&listen, &csv, &plots] {
        fs::create_dir_all(dir).unwrap_or_else(|err| panic!("mkdir {}: {err}", dir.display()));
    }

    report.add("state_bytes", mpc_guitar_dsp_state_bytes());
    report.add(
        "state_bytes_limit",
        if mpc_guitar_dsp_state_bytes() <= 16_384 {
            "fits"
        } else {
            "OVERFLOW"
        },
    );
    if mpc_guitar_dsp_state_bytes() > 16_384 {
        report.failed = true;
    }
    host_info(&mut report);

    eprintln!("sanity");
    sanity(&mut report);
    eprintln!("smoothers and tone");
    smoothers_and_tone(&mut report, &csv, &plots, &listen);
    eprintln!("wah");
    wah(&mut report, &csv, &plots, &listen);
    eprintln!("drive");
    drive(&mut report, &csv, &plots, &listen);
    eprintln!("tremolo, reverse, routing");
    tremolo_reverse_routing(&mut report, &listen);
    eprintln!("cabinets");
    let factories = load_factory(irs_dir);
    if factories.is_empty() {
        report.fail("cab.missing", irs_dir.display().to_string());
    }
    cabinets(&mut report, &factories, &listen);
    eprintln!("resample and crossfade");
    resample_and_crossfade(&mut report);
    eprintln!("levels");
    levels(&mut report, &factories, &listen);
    eprintln!("cpu");
    cpu(&mut report, &csv, &plots);
    if let Some(path) = di {
        eprintln!("user DI {}", path.display());
        render_di(&mut report, path, &factories, &listen);
    } else {
        report.add("di", "not provided (pass --di path.wav)");
    }
    report
}

fn host_info(report: &mut Report) {
    let model = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let name = model
        .lines()
        .find(|line| line.starts_with("model name"))
        .and_then(|line| line.split(':').nth(1))
        .map(str::trim)
        .unwrap_or("unknown");
    report.add("host.cpu", name);
    report.add(
        "host.note",
        "timings are this machine, not an MPC Cortex-A17/A55",
    );
    if let Some(mxcsr) = mxcsr() {
        report.add("host.mxcsr", format!("0x{mxcsr:08x}"));
        report.add("host.ftz", (mxcsr & 0x8000) != 0);
        report.add("host.daz", (mxcsr & 0x0040) != 0);
    }
}

fn mxcsr() -> Option<u32> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut value = 0u32;
        unsafe {
            std::arch::asm!(
                "stmxcsr [{ptr}]",
                ptr = in(reg) &mut value,
                options(nostack, preserves_flags)
            );
        }
        Some(value)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

fn sanity(report: &mut Report) {
    let mut engine = Engine::new(48_000.0);
    let input = signals::noise(4096, 0.3, 3);
    for block in [1usize, 32, 128, 512] {
        engine.block = block;
        let mut params = Params::default();
        params.mix = 0.0;
        let y = engine.play_from_reset(&input, &params, None);
        let err = input
            .iter()
            .zip(&y)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        report.add(
            &format!("sanity.mix0_err.block{block}"),
            format!("{err:.3e}"),
        );
        if err != 0.0 {
            report.fail(
                "sanity.mix0",
                format!("block {block} leaked wet audio, err {err}"),
            );
        }
    }
    engine.block = 128;
    let params = Params::default();
    let reference = {
        engine.block = 1;
        engine.play_from_reset(&input, &params, None)
    };
    for block in [32usize, 128, 512] {
        engine.block = block;
        let y = engine.play_from_reset(&input, &params, None);
        let err = reference
            .iter()
            .zip(&y)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        report.add(&format!("sanity.block_err.{block}"), format!("{err:.3e}"));
        if err != 0.0 {
            report.fail("sanity.block", format!("block {block} diverged by {err}"));
        }
    }
    engine.block = 128;
    let y = engine.play(
        &signals::impulse((48_000.0 * 0.05) as usize, 1.0),
        &params,
        None,
    );
    let peak_at = y
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.abs().partial_cmp(&b.abs()).unwrap())
        .map(|(i, _)| i)
        .unwrap_or(0);
    report.add("sanity.direct_peak_sample", peak_at);
    if peak_at != 0 {
        report.fail("sanity.latency", format!("direct peak at sample {peak_at}"));
    }
    guard(report, "sanity.direct", &y);
}

fn smoothers_and_tone(report: &mut Report, csv: &Path, plots: &Path, listen: &Path) {
    for sr in [44_100.0f32, 48_000.0, 96_000.0] {
        let ms = gain_smooth_ms(sr);
        let samples = ms * f64::from(sr) / 1_000.0;
        let rate = hz(sr);
        report.add(&format!("smooth.gain_ms.{rate}"), format!("{ms:.3}"));
        report.add(
            &format!("smooth.gain_samples.{rate}"),
            format!("{samples:.1}"),
        );
    }

    let mut engine = Engine::new(48_000.0);
    let noise = signals::noise((48_000.0 * 1.0) as usize, 0.25, 9);
    let control = automation_delta(&mut engine, &noise, 1, 128, |_, _| {});
    report.add("zipper.control_db", format!("{control:.2}"));
    if control > -120.0 {
        report.fail(
            "zipper.control",
            format!("constant params changed with block size ({control:.2} dB)"),
        );
    }
    let tone_fast = automation_delta(&mut engine, &noise, 1, 128, |params, t| {
        let u = (t / 0.15).clamp(0.0, 1.0);
        params.tone_hz = (400.0 + u * 3_600.0) as f32;
    });
    let tone_slow = automation_delta(&mut engine, &noise, 1, 128, |params, t| {
        let u = (t / 1.0).min(1.0);
        params.tone_hz = (400.0 + u * 3_600.0) as f32;
    });
    let tone_512 = automation_delta(&mut engine, &noise, 1, 512, |params, t| {
        let u = (t / 0.15).clamp(0.0, 1.0);
        params.tone_hz = (400.0 + u * 3_600.0) as f32;
    });
    report.add(
        "zipper.tone_db.ramp150ms.block128",
        format!("{tone_fast:.2}"),
    );
    report.add("zipper.tone_db.ramp1s.block128", format!("{tone_slow:.2}"));
    report.add(
        "zipper.tone_db.ramp150ms.block512",
        format!("{tone_512:.2}"),
    );
    let gain_zip = automation_delta(&mut engine, &noise, 1, 128, |params, t| {
        let u = (t / 0.15).clamp(0.0, 1.0);
        params.gain_db = (-12.0 + u * 24.0) as f32;
    });
    report.add(
        "zipper.gain_db.ramp150ms.block128",
        format!("{gain_zip:.2}"),
    );

    let mut curves = Vec::new();
    let mut listen_parts = Vec::new();
    let pluck = signals::pluck(48_000.0, 196.0, 0.8, 0.996, 5);
    listen_parts.push(pluck.clone());
    for cutoff in [20_000.0f32, 2_500.0, 800.0] {
        let mut params = Params::default();
        params.tone_hz = cutoff;
        let ir = engine.play(
            &signals::impulse((48_000.0 * 0.25) as usize, 1.0),
            &params,
            None,
        );
        guard(report, &format!("tone.{cutoff}"), &ir);
        let mut rows = Vec::new();
        for &hz in &[
            80.0, 200.0, 400.0, 800.0, 1_000.0, 2_500.0, 5_000.0, 8_000.0, 10_000.0, 15_000.0,
        ] {
            let (mag, _) = analyze::dft_at(&ir, 48_000.0, hz);
            rows.push((hz, db20(mag)));
            let cutoff_label = label_hz(cutoff);
            let hz_label = label_hz(hz as f32);
            report.add(
                &format!("tone.mag_db.48000.{cutoff_label}.{hz_label}"),
                format!("{:.3}", db20(mag)),
            );
        }
        // Log sweep of the same impulse for the plot.
        let mut plot_rows = Vec::new();
        for i in 0..64 {
            let t = i as f64 / 63.0;
            let hz = 40.0 * (18_000.0 / 40.0_f64).powf(t);
            let (mag, _) = analyze::dft_at(&ir, 48_000.0, hz);
            plot_rows.push((hz, db20(mag)));
        }
        wavio::write_csv(
            &csv.join(format!("tone_{}.csv", label_hz(cutoff))),
            "hz,db",
            plot_rows.iter().copied(),
        );
        curves.push((cutoff, plot_rows));
        listen_parts.push(engine.play(&pluck, &params, None));
    }
    for sr in [44_100.0f32, 48_000.0, 96_000.0] {
        let mut engine = Engine::new(sr);
        let mut params = Params::default();
        params.tone_hz = 20_000.0;
        let ir = engine.play(&signals::impulse((sr * 0.1) as usize, 1.0), &params, None);
        for &hz in &[5_000.0, 10_000.0, 15_000.0] {
            if hz >= f64::from(sr) * 0.49 {
                continue;
            }
            let (mag, _) = analyze::dft_at(&ir, f64::from(sr), hz);
            report.add(
                &format!(
                    "tone.mag_db.{}.{}.{}",
                    hz_tag(sr),
                    label_hz(20_000.0),
                    label_hz(hz as f32)
                ),
                format!("{:.3}", db20(mag)),
            );
        }
    }
    let owned: Vec<(String, Vec<(f64, f64)>)> = curves
        .iter()
        .map(|(cutoff, rows)| (format!("{} Hz", label_hz(*cutoff)), rows.clone()))
        .collect();
    let series: Vec<Series<'_>> = owned
        .iter()
        .map(|(name, rows)| Series { name, xy: rows })
        .collect();
    plot::line_chart(
        &plots.join("tone.svg"),
        "Tone low-pass, direct cab, gain 0 dB",
        "Hz",
        "dB",
        &series,
        true,
    );
    write_take(
        report,
        &listen.join("01_tone.wav"),
        48_000,
        &listen_parts,
        "dry | tone 20 kHz | tone 2.5 kHz | tone 800 Hz",
    );
}

fn wah(report: &mut Report, csv: &Path, plots: &Path, listen: &Path) {
    let mut engine = Engine::new(48_000.0);
    let sr = 48_000.0f32;
    let probe = 8_000.0f32;
    let mut signal = Vec::new();
    let attack_at = (0.10 * f64::from(sr)) as usize;
    let release_at = (0.50 * f64::from(sr)) as usize;
    let end = (1.10 * f64::from(sr)) as usize;
    for i in 0..end {
        let tone = 0.002
            * (2.0 * std::f64::consts::PI * f64::from(probe) * i as f64 / f64::from(sr)).sin()
                as f32;
        let dc = if (attack_at..release_at).contains(&i) {
            0.30
        } else {
            0.0
        };
        signal.push(tone + dc);
    }
    let mut params = Params::default();
    params.wah_sweep = 100.0;
    params.wah_sens = 50.0;
    engine.reset(&params);
    let mut left = signal.clone();
    let mut right = signal.clone();
    engine.process(&mut left, &mut right, &params, None);
    guard(report, "wah.envelope", &left);
    let env = analyze::probe_amplitude(
        &left,
        sr,
        probe,
        (0.004 * f64::from(sr)) as usize,
        (0.001 * f64::from(sr)) as usize,
    );
    let level = |from: f64, to: f64| {
        let a = (from * f64::from(sr)) as usize;
        let b = (to * f64::from(sr)) as usize;
        let values: Vec<f64> = env
            .iter()
            .filter(|(s, _)| (a..b).contains(s))
            .map(|(_, v)| *v)
            .collect();
        if values.is_empty() {
            0.0
        } else {
            values.iter().sum::<f64>() / values.len() as f64
        }
    };
    let closed = level(0.04, 0.09);
    let open = level(0.40, 0.48);
    let released = level(0.95, 1.08);
    report.add("wah.probe_closed", format!("{closed:.6e}"));
    report.add("wah.probe_open", format!("{open:.6e}"));
    report.add(
        "wah.open_over_closed_db",
        format!("{:.2}", db20(open) - db20(closed)),
    );
    if let Some(ms) = analyze::crossing_ms(&env, sr, attack_at, closed, open, 0.63) {
        report.add("wah.attack_63_ms", format!("{ms:.2}"));
    }
    if let Some(ms) = analyze::crossing_ms(&env, sr, release_at, open, released, 0.63) {
        report.add("wah.release_63_ms", format!("{ms:.2}"));
    }
    wavio::write_csv(
        &csv.join("wah_envelope.csv"),
        "sample,probe_amp",
        env.iter().map(|(s, v)| (*s as f64, *v)),
    );

    let freqs = [
        100.0, 200.0, 350.0, 500.0, 800.0, 1_200.0, 1_800.0, 2_500.0, 3_000.0, 4_000.0, 6_000.0,
        8_000.0,
    ];
    let mut open_curve = Vec::new();
    let mut bypass_curve = Vec::new();
    for &freq in &freqs {
        let open_mag = wah_mag(&mut engine, freq, 100.0);
        let bypass_mag = wah_mag(&mut engine, freq, 0.0);
        let rel = db20(open_mag) - db20(bypass_mag);
        open_curve.push((freq, rel));
        bypass_curve.push((freq, 0.0));
        let freq_label = label_hz(freq as f32);
        report.add(
            &format!("wah.rel_db.sweep100.{freq_label}"),
            format!("{rel:.2}"),
        );
    }
    let peak = open_curve
        .iter()
        .map(|(_, db)| *db)
        .fold(f64::MIN, f64::max);
    report.add("wah.peak_boost_db", format!("{peak:.2}"));
    wavio::write_csv(
        &csv.join("wah_response.csv"),
        "hz,db_vs_bypass",
        open_curve.iter().copied(),
    );
    plot::line_chart(
        &plots.join("wah.svg"),
        "Touch Wah sweep 100 vs sweep off, envelope held open",
        "Hz",
        "dB",
        &[Series {
            name: "sweep 100",
            xy: &open_curve,
        }],
        true,
    );
    let _ = bypass_curve;

    let pluck = signals::pluck(sr, 196.0, 0.7, 0.996, 8);
    let mut parts = vec![pluck.clone()];
    for sweep in [0.0, 40.0, 75.0, 100.0] {
        params.wah_sweep = sweep;
        parts.push(engine.play(&pluck, &params, None));
    }
    write_take(
        report,
        &listen.join("02_wah.wav"),
        48_000,
        &parts,
        "dry | sweep 0 | 40 | 75 | 100",
    );
}

fn wah_mag(engine: &mut Engine, freq: f64, sweep: f32) -> f64 {
    let sr = engine.sr;
    let n = (0.30 * f64::from(sr)) as usize;
    let mut params = Params::default();
    params.wah_sweep = sweep;
    params.wah_sens = 80.0;
    let mut x = Vec::with_capacity(n);
    for i in 0..n {
        let tone = 0.01 * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(sr)).sin();
        let dc = if sweep > 0.0 { 0.35 } else { 0.0 };
        x.push((tone + dc) as f32);
    }
    let y = engine.play(&x, &params, None);
    let skip = (0.12 * f64::from(sr)) as usize;
    let window = &y[skip.min(y.len())..];
    // Remove the DC pedestal, then measure the probe.
    let mean = analyze::mean(window);
    let mut ac = window.to_vec();
    for sample in &mut ac {
        *sample -= mean as f32;
    }
    let (mag, _) = analyze::dft_at(&ac, f64::from(sr), freq);
    mag / 0.01
}

fn drive(report: &mut Report, csv: &Path, plots: &Path, listen: &Path) {
    let mut spectra = Vec::new();
    for sr in [44_100.0f32, 48_000.0, 96_000.0] {
        let mut engine = Engine::new(sr);
        for &(target, amp, drive, blend, tag) in &[
            (80.0f32, 0.30, 100.0, 100.0, "low"),
            (1_000.0, 0.25, 100.0, 100.0, "mid"),
            (6_000.0, 0.25, 100.0, 100.0, "high"),
            (6_000.0, 0.25, 0.0, 100.0, "high_off"),
            (1_000.0, 0.25, 100.0, 0.0, "mid_blend0"),
        ] {
            if target > sr * 0.45 {
                continue;
            }
            let dist = render_distortion(&mut engine, target, amp, drive, blend);
            let rate = hz_tag(sr);
            guard_distortion(report, &format!("drive.{tag}.{rate}"), &dist);
            report.add(
                &format!("drive.thd.{tag}.{rate}"),
                format!("{:.6}", dist.thd),
            );
            report.add(
                &format!("drive.thdn.{tag}.{rate}"),
                format!("{:.6}", dist.thdn),
            );
            report.add(
                &format!("drive.alias_db.{tag}.{rate}"),
                format!("{:.2}", dist.alias_rel_db),
            );
            report.add(
                &format!("drive.alias_hz.{tag}.{rate}"),
                format!("{:.1}", dist.alias_hz),
            );
            report.add(
                &format!("drive.fund_db.{tag}.{rate}"),
                format!("{:.2}", dist.fundamental_db),
            );
            if tag == "high" && (sr == 44_100.0 || sr == 96_000.0) {
                let pooled = pool_spectrum(&dist.spectrum_db, sr, 700);
                wavio::write_csv(
                    &csv.join(format!("drive_spectrum_{}.csv", hz_tag(sr))),
                    "hz,db",
                    pooled.iter().copied(),
                );
                spectra.push((sr, pooled));
            }
        }
    }
    if spectra.len() == 2 {
        plot::line_chart(
            &plots.join("drive_alias.svg"),
            "6 kHz sine, Drive 100, Blend 100",
            "Hz",
            "dBFS",
            &[
                Series {
                    name: "44.1 kHz",
                    xy: &spectra[0].1,
                },
                Series {
                    name: "96 kHz",
                    xy: &spectra[1].1,
                },
            ],
            true,
        );
    }

    let mut engine = Engine::new(48_000.0);
    let skewed = signals::skewed_tone(48_000.0, 400.0, 0.6);
    let mut driven = Params::default();
    driven.drive = 100.0;
    driven.drive_blend = 100.0;
    let y_on = engine.play(&skewed, &driven, None);
    let y_off = engine.play(&skewed, &Params::default(), None);
    let tail = (0.20 * 48_000.0) as usize;
    let on_tail = &y_on[y_on.len().saturating_sub(tail)..];
    let off_tail = &y_off[y_off.len().saturating_sub(tail)..];
    report.add(
        "drive.dc_db.on",
        format!("{:.2}", db20(analyze::mean(on_tail).abs())),
    );
    report.add(
        "drive.dc_db.off",
        format!("{:.2}", db20(analyze::mean(off_tail).abs())),
    );
    report.add(
        "drive.dc_vs_rms_db",
        format!(
            "{:.2}",
            db20(analyze::mean(on_tail).abs()) - db20(analyze::rms(on_tail))
        ),
    );
    guard(report, "drive.dc", &y_on);

    // Crossover sum: Drive barely on, Blend 0, versus Drive off. Both include Tone.
    let n = (48_000.0 * 1.0) as usize;
    let mut bare = Params::default();
    bare.drive = 1.0;
    bare.drive_blend = 0.0;
    let y_x = engine.play(&signals::impulse(n, 1.0), &bare, None);
    let y_d = engine.play(&signals::impulse(n, 1.0), &Params::default(), None);
    guard(report, "xover.on", &y_x);
    guard(report, "xover.off", &y_d);
    let freqs = [
        40.0, 80.0, 125.0, 180.0, 250.0, 350.0, 500.0, 800.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0,
        12_000.0,
    ];
    let mut rows = Vec::new();
    let mut worst = 0.0f64;
    for hz in freqs {
        let rel = complex_div_db(&y_x, &y_d, 48_000.0, hz);
        rows.push((hz, rel));
        let freq_label = label_hz(hz as f32);
        report.add(&format!("xover.dev_db.{freq_label}"), format!("{rel:.3}"));
        worst = worst.max(rel.abs());
    }
    report.add("xover.dev_db_max", format!("{worst:.3}"));
    let gd_ms = group_delay_ms(&y_x, &y_d, 48_000.0, 240.0, 260.0);
    report.add("xover.gd_ms_250", format!("{gd_ms:.3}"));
    wavio::write_csv(&csv.join("crossover.csv"), "hz,db", rows.iter().copied());
    plot::line_chart(
        &plots.join("crossover.svg"),
        "Drive on / Blend 0 relative to Drive off",
        "Hz",
        "dB",
        &[Series {
            name: "crossover sum",
            xy: &rows,
        }],
        true,
    );

    let pluck = signals::pluck(48_000.0, 196.0, 0.8, 0.996, 13);
    let high = signals::pluck(48_000.0, 523.0, 0.6, 0.992, 17);
    let mut parts = vec![pluck.clone()];
    for drive in [0.0, 40.0, 100.0] {
        let mut params = Params::default();
        params.drive = drive;
        parts.push(engine.play(&pluck, &params, None));
    }
    let mut hot = Params::default();
    hot.drive = 100.0;
    parts.push(engine.play(&high, &hot, None));
    write_take(
        report,
        &listen.join("03_drive.wav"),
        48_000,
        &parts,
        "dry low pluck | drive 0 | 40 | 100 | high pluck drive 100",
    );

    let mut alias_parts = Vec::new();
    for drive in [0.0, 100.0] {
        let mut params = Params::default();
        params.drive = drive;
        alias_parts.push(engine.play(&signals::sine(48_000.0, 6_000.0, 0.6, 0.25), &params, None));
    }
    write_take(
        report,
        &listen.join("04_drive_alias.wav"),
        48_000,
        &alias_parts,
        "6 kHz drive off | drive 100",
    );
}

fn tremolo_reverse_routing(report: &mut Report, listen: &Path) {
    let mut engine = Engine::new(48_000.0);
    let sr = 48_000.0f32;
    let dc = signals::dc((sr * 1.2) as usize, 0.5);
    for rate in [4.0f64, 16.0] {
        let mut params = Params::default();
        params.trem_depth = 100.0;
        params.trem_hz = rate;
        let y = engine.play(&dc, &params, None);
        guard(report, &format!("trem.{rate}"), &y);
        // Skip the onset. The DC itself steps; the tremolo body is what can click.
        let body = &y[(0.050 * f64::from(sr)) as usize..];
        let min = body.iter().copied().fold(f32::MAX, f32::min);
        let max = body.iter().copied().fold(f32::MIN, f32::max);
        report.add(
            &format!("trem.min_gain.{rate}"),
            format!("{:.5}", f64::from(min) / 0.5),
        );
        report.add(
            &format!("trem.max_gain.{rate}"),
            format!("{:.5}", f64::from(max) / 0.5),
        );
        let pp = f64::from(max - min);
        report.add(&format!("trem.pp.{rate}"), format!("{pp:.5}"));
        let ideal_step = 0.25 * 2.0 * std::f64::consts::PI * rate / f64::from(sr);
        let ratio = f64::from(analyze::max_abs_diff(body)) / ideal_step;
        report.add(&format!("trem.step_ratio.{rate}"), format!("{ratio:.3}"));
    }

    let pluck = signals::chord(sr, 1.0);
    let mut parts = Vec::new();
    for depth in [0.0, 50.0, 100.0] {
        let mut params = Params::default();
        params.trem_depth = depth;
        params.trem_hz = 4.0;
        parts.push(engine.play(&pluck, &params, None));
    }
    write_take(
        report,
        &listen.join("05_tremolo.wav"),
        48_000,
        &parts,
        "depth 0 | 50 | 100 at 4 Hz",
    );

    // Reverse grain boundaries on a steady sine.
    let sine = signals::sine(sr, 440.0, 2.0, 0.4);
    let mut open = Params::default();
    open.reverse_level = 100.0;
    open.reverse_repeats = 0.0;
    open.reverse_duck = 0.0;
    open.reverse_seconds = 0.20;
    let y_echo = engine.play_from_reset(&sine, &open, None);
    let y_dry = engine.play_from_reset(&sine, &Params::default(), None);
    let echo = sub(&y_echo, &y_dry);
    guard(report, "reverse.echo", &echo);
    let period = reverse_length(0.20, sr);
    report.add("reverse.grain_samples", period);
    report.add(
        "reverse.boundary_step_ratio",
        format!("{:.3}", analyze::boundary_step_ratio(&echo, period)),
    );
    report.add("reverse.echo_peak", format!("{:.4}", analyze::peak(&echo)));

    // Duck: a burst, then silence.
    let mut burst = vec![0.0f32; (2.0 * f64::from(sr)) as usize];
    let burst_from = (0.08 * f64::from(sr)) as usize;
    let burst_to = (0.38 * f64::from(sr)) as usize;
    for (i, sample) in burst.iter_mut().enumerate().take(burst_to).skip(burst_from) {
        *sample =
            0.4 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / f64::from(sr)).sin() as f32;
    }
    let mut unducked = open.clone();
    unducked.reverse_seconds = 0.30;
    unducked.reverse_repeats = 40.0;
    unducked.reverse_duck = 0.0;
    unducked.reverse_level = 100.0;
    let mut ducked = unducked.clone();
    ducked.reverse_duck = 100.0;
    let mut off = unducked.clone();
    off.reverse_level = 0.0;
    let e_open = sub(
        &engine.play_from_reset(&burst, &unducked, None),
        &engine.play_from_reset(&burst, &off, None),
    );
    let e_duck = sub(
        &engine.play_from_reset(&burst, &ducked, None),
        &engine.play_from_reset(&burst, &off, None),
    );
    let during = burst_from + (0.05 * f64::from(sr)) as usize..burst_to;
    let after = (0.55 * f64::from(sr)) as usize..(0.90 * f64::from(sr)) as usize;
    let duck_db = db20(analyze::rms(&e_duck[during.clone()])) - db20(analyze::rms(&e_open[during]));
    let after_db = db20(analyze::rms(&e_duck[after.clone()])) - db20(analyze::rms(&e_open[after]));
    report.add("reverse.duck_during_db", format!("{duck_db:.2}"));
    report.add("reverse.duck_after_db", format!("{after_db:.2}"));

    // Feedback clamp: hot gain versus unity, late in the tail.
    let hot_sine = signals::sine(sr, 200.0, 2.0, 0.8);
    let mut unity = Params::default();
    unity.reverse_level = 80.0;
    unity.reverse_repeats = 100.0;
    unity.reverse_duck = 0.0;
    unity.reverse_seconds = 0.30;
    unity.gain_db = 0.0;
    let mut hot = unity.clone();
    hot.gain_db = 18.0;
    let late = (1.4 * f64::from(sr)) as usize..(2.0 * f64::from(sr)) as usize;
    for (label, params) in [("0db", unity), ("18db", hot)] {
        // The level-off render has to use the same Gain, or the dry path does not cancel.
        let mut bare = params.clone();
        bare.reverse_level = 0.0;
        let echo = sub(
            &engine.play_from_reset(&hot_sine, &params, None),
            &engine.play_from_reset(&hot_sine, &bare, None),
        );
        let window = &echo[late.clone()];
        // Not coherent with a fixed bin; report crest and a coarse THD via the analyzer
        // on the last power-of-two window at the nearest 200 Hz bin.
        let n = 8192;
        let slice = &window[window.len() - n..];
        let (freq, bin) = signals::coherent(sr, n, 200.0);
        let _ = freq;
        let dist = analyze::analyze_sine(slice, sr, bin);
        report.add(
            &format!("reverse.tail_thd.{label}"),
            format!("{:.4}", dist.thd),
        );
        report.add(
            &format!("reverse.tail_peak.{label}"),
            format!("{:.3}", analyze::peak(window)),
        );
    }

    let phrase = signals::chord(sr, 1.2);
    let mut musical = Params::default();
    musical.reverse_level = 55.0;
    musical.reverse_repeats = 45.0;
    musical.reverse_duck = 0.0;
    musical.reverse_seconds = 0.45;
    let mut musical_duck = musical.clone();
    musical_duck.reverse_duck = 100.0;
    write_take(
        report,
        &listen.join("06_reverse.wav"),
        48_000,
        &[
            engine.play(&phrase, &Params::default(), None),
            engine.play(&phrase, &musical, None),
            engine.play(&phrase, &musical_duck, None),
        ],
        "dry | echo duck off | echo duck 100",
    );

    // Trem Position switch with both effects off still fades the wet path out and back.
    let n = (1.0 * f64::from(sr)) as usize;
    let half = n / 2;
    let input = vec![0.5f32; n];
    let before = Params::default();
    let mut after = before.clone();
    after.trem_after = 1;
    engine.reset(&before);
    let mut left = input.clone();
    let mut right = input;
    engine.process(&mut left[..half], &mut right[..half], &before, None);
    engine.process(&mut left[half..], &mut right[half..], &after, None);
    guard(report, "route", &left);
    let mut min = f32::MAX;
    let mut below = 0usize;
    let mut first = None;
    let mut last = 0usize;
    for (i, sample) in left.iter().enumerate().skip(half - 2_000).take(20_000) {
        min = min.min(*sample);
        if *sample < 0.475 {
            below += 1;
            if first.is_none() {
                first = Some(i);
            }
            last = i;
        }
    }
    report.add("route.min", format!("{:.5}", min));
    report.add(
        "route.below_95_ms",
        format!("{:.2}", below as f64 / f64::from(sr) * 1_000.0),
    );
    if let Some(start) = first {
        report.add(
            "route.dip_span_ms",
            format!("{:.2}", (last - start) as f64 / f64::from(sr) * 1_000.0),
        );
    }
}

fn cabinets(report: &mut Report, factories: &[Factory], listen: &Path) {
    let mut engine = Engine::new(48_000.0);
    let capture = (48_000.0 * 1.15) as usize;
    let direct = engine.play(&signals::impulse(capture, 1.0), &Params::default(), None);
    let direct_band = analyze::band_power(&direct, 48_000.0);
    report.add("cab.direct_band_db", format!("{:.3}", db10(direct_band)));
    let mut indices = Vec::new();
    for factory in factories {
        indices.push(engine.load_ir(&factory.used, factory.rate));
    }
    let pluck = signals::pluck(48_000.0, 196.0, 0.7, 0.996, 21);
    let mut parts = vec![pluck.clone()];
    for (factory, index) in factories.iter().zip(indices) {
        let y = engine.play(
            &signals::impulse(capture, 1.0),
            &Params::default(),
            Some(index),
        );
        guard(report, &format!("cab.{}", factory.slug), &y);
        let band = db10(analyze::band_power(&y, 48_000.0) / direct_band);
        let peak = analyze::peak(&y);
        let peak_at = y
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.abs().partial_cmp(&b.abs()).unwrap())
            .map(|(i, _)| i)
            .unwrap_or(0);
        let onset = analyze::onset(&y, -60.0).unwrap_or(0);
        report.add(&format!("cab.{}.name", factory.slug), &factory.name);
        report.add(
            &format!("cab.{}.band_db", factory.slug),
            format!("{band:.3}"),
        );
        report.add(
            &format!("cab.{}.peak_db", factory.slug),
            format!("{:.2}", db20(f64::from(peak))),
        );
        report.add(&format!("cab.{}.peak_sample", factory.slug), peak_at);
        report.add(&format!("cab.{}.onset_60db", factory.slug), onset);
        let src_peak = analyze::peak(&factory.full).max(1e-12);
        let last = factory.used.last().copied().unwrap_or(0.0);
        let next = factory.full.get(factory.used.len()).copied().unwrap_or(0.0);
        report.add(
            &format!("cab.{}.truncated", factory.slug),
            factory.full.len() > factory.used.len(),
        );
        report.add(
            &format!("cab.{}.src_seconds", factory.slug),
            format!("{:.3}", factory.full.len() as f64 / f64::from(factory.rate)),
        );
        report.add(
            &format!("cab.{}.cut_step_db", factory.slug),
            format!("{:.2}", db20(f64::from(last.abs()) / f64::from(src_peak))),
        );
        report.add(
            &format!("cab.{}.original_step_db", factory.slug),
            format!(
                "{:.2}",
                db20(f64::from((last - next).abs()) / f64::from(src_peak))
            ),
        );
        parts.push(engine.play(&pluck, &Params::default(), Some(index)));
    }
    write_take(
        report,
        &listen.join("07_cabs.wav"),
        48_000,
        &parts,
        "dry then each factory cabinet",
    );

    // One cabinet at the other two rates, to check the normaliser under resampling.
    if let Some(factory) = factories.first() {
        for sr in [44_100.0f32, 96_000.0] {
            let mut engine = Engine::new(sr);
            let index = engine.load_ir(&factory.used, factory.rate);
            let n = (f64::from(sr) * 0.5) as usize;
            let direct = engine.play(&signals::impulse(n, 1.0), &Params::default(), None);
            let y = engine.play(&signals::impulse(n, 1.0), &Params::default(), Some(index));
            let band = db10(
                analyze::band_power(&y, f64::from(sr))
                    / analyze::band_power(&direct, f64::from(sr)),
            );
            report.add(
                &format!("cab.{}.band_db.{}", factory.slug, hz_tag(sr)),
                format!("{band:.3}"),
            );
        }
    }
}

fn resample_and_crossfade(report: &mut Report) {
    let attenuation = resample_tone(30_000.0, 96_000.0, 44_100.0);
    let pass = resample_tone(1_000.0, 48_000.0, 44_100.0);
    report.add(
        "resample.image_30k_96_to_441_db",
        format!("{attenuation:.2}"),
    );
    report.add("resample.pass_1k_48_to_441_db", format!("{pass:.3}"));

    let mut engine = Engine::new(48_000.0);
    let a = engine.load_ir(&signals::synthetic_cab(1_200, 48_000.0, 3), 48_000.0);
    let b = engine.load_ir(&signals::synthetic_cab(1_800, 48_000.0, 4), 48_000.0);
    let input = signals::noise(4_000, 0.2, 6);
    engine.block = 128;
    engine.reset(&Params::default());
    let switched = engine.process_varying(&input, 128, |offset| {
        let ir = if offset < 1_000 { Some(a) } else { Some(b) };
        (Params::default(), ir)
    });
    let only_b = engine.play_from_reset(&input, &Params::default(), Some(b));
    guard(report, "fade.switch", &switched);
    let mut matched = None;
    for n in 1_000..switched.len() {
        let err = (switched[n] - only_b[n]).abs();
        if err < 2.0e-4 {
            let hold = switched[n..]
                .iter()
                .zip(&only_b[n..])
                .take(128)
                .all(|(x, y)| (x - y).abs() < 2.0e-4);
            if hold {
                matched = Some(n);
                break;
            }
        }
    }
    if let Some(sample) = matched {
        let delta = sample - 1_000;
        report.add("fade.samples_after_request", delta);
        report.add("fade.ms_at_48k", format!("{:.2}", delta as f64 / 48.0));
    } else {
        report.fail(
            "fade.match",
            "switched IR did not settle on the new cabinet",
        );
    }
}

fn levels(report: &mut Report, factories: &[Factory], listen: &Path) {
    let mut engine = Engine::new(48_000.0);
    let mut cab = None;
    if let Some(factory) = factories.first() {
        cab = Some(engine.load_ir(&factory.used, factory.rate));
    }
    let pluck = signals::chord(48_000.0, 1.0);
    report.add(
        "level.dry_rms_db",
        format!("{:.2}", db20(analyze::rms(&pluck))),
    );
    report.add(
        "level.dry_peak_db",
        format!("{:.2}", db20(f64::from(analyze::peak(&pluck)))),
    );
    let cases: Vec<(&str, Params, Option<usize>)> = vec![
        ("tone20k", Params::default(), None),
        (
            "tone2500",
            {
                let mut p = Params::default();
                p.tone_hz = 2_500.0;
                p
            },
            None,
        ),
        (
            "tone800",
            {
                let mut p = Params::default();
                p.tone_hz = 800.0;
                p
            },
            None,
        ),
        (
            "wah100",
            {
                let mut p = Params::default();
                p.wah_sweep = 100.0;
                p
            },
            None,
        ),
        (
            "drive40",
            {
                let mut p = Params::default();
                p.drive = 40.0;
                p
            },
            None,
        ),
        (
            "drive100",
            {
                let mut p = Params::default();
                p.drive = 100.0;
                p
            },
            None,
        ),
        (
            "gain12",
            {
                let mut p = Params::default();
                p.gain_db = 12.0;
                p
            },
            cab,
        ),
        ("first_cab", Params::default(), cab),
    ];
    let mut chain = Params::default();
    chain.wah_sweep = 65.0;
    chain.wah_sens = 55.0;
    chain.drive = 50.0;
    chain.drive_blend = 85.0;
    chain.tone_hz = 3_500.0;
    chain.trem_hz = 4.0;
    chain.trem_depth = 40.0;
    chain.reverse_seconds = 0.30;
    chain.reverse_repeats = 30.0;
    chain.reverse_duck = 55.0;
    chain.reverse_level = 30.0;
    let mut rendered = Vec::new();
    for (name, params, ir) in &cases {
        let y = engine.play(&pluck, params, *ir);
        guard(report, &format!("level.{name}"), &y);
        report.add(
            &format!("level.{name}.rms_db"),
            format!("{:.2}", db20(analyze::rms(&y))),
        );
        report.add(
            &format!("level.{name}.peak_db"),
            format!("{:.2}", db20(f64::from(analyze::peak(&y)))),
        );
        report.add(
            &format!("level.{name}.rms_vs_dry_db"),
            format!("{:.2}", db20(analyze::rms(&y)) - db20(analyze::rms(&pluck))),
        );
        if *name == "tone20k" || *name == "first_cab" || *name == "drive100" {
            rendered.push(y);
        }
    }
    let chain_y = engine.play(&pluck, &chain, cab);
    guard(report, "level.chain", &chain_y);
    report.add(
        "level.chain.rms_db",
        format!("{:.2}", db20(analyze::rms(&chain_y))),
    );
    report.add(
        "level.chain.peak_db",
        format!("{:.2}", db20(f64::from(analyze::peak(&chain_y)))),
    );
    rendered.push(chain_y);
    write_take(
        report,
        &listen.join("08_chain.wav"),
        48_000,
        &rendered,
        "tone 20 kHz direct | first cab | drive 100 | chain",
    );
}

fn cpu(report: &mut Report, csv: &Path, plots: &Path) {
    let sr = 48_000.0f32;
    let seconds = 1.0f64;
    let n = (f64::from(sr) * seconds) as usize;
    let input = signals::noise(n, 0.2, 19);
    let mut rows = Vec::new();

    let direct = bench(sr, &input, |_, _| {}, &Params::default(), None);
    push_cpu(report, &mut rows, "direct", direct);
    let mut wah = Params::default();
    wah.wah_sweep = 100.0;
    let wah_cpu = bench(sr, &input, |_, _| {}, &wah, None);
    push_cpu(report, &mut rows, "wah", wah_cpu);
    let mut drive = Params::default();
    drive.drive = 100.0;
    let drive_cpu = bench(sr, &input, |_, _| {}, &drive, None);
    push_cpu(report, &mut rows, "drive", drive_cpu);
    let mut echo = Params::default();
    echo.reverse_level = 70.0;
    echo.reverse_repeats = 40.0;
    let echo_cpu = bench(sr, &input, |_, _| {}, &echo, None);
    push_cpu(report, &mut rows, "reverse", echo_cpu);

    let short = bench(
        sr,
        &input,
        |engine, _| {
            engine.load_ir(
                &signals::synthetic_cab((0.10 * f64::from(sr)) as usize, sr, 2),
                sr,
            );
        },
        &Params::default(),
        Some(0),
    );
    push_cpu(report, &mut rows, "cab_100ms", short);
    let long = bench(
        sr,
        &input,
        |engine, _| {
            engine.load_ir(&signals::synthetic_cab(sr as usize, sr, 2), sr);
        },
        &Params::default(),
        Some(0),
    );
    push_cpu(report, &mut rows, "cab_1s", long);

    let (spike_med, spike_max, spike_p99) = block_spike(sr);
    report.add("cpu.cab_1s.block32_median_us", format!("{:.2}", spike_med));
    report.add("cpu.cab_1s.block32_max_us", format!("{:.2}", spike_max));
    report.add("cpu.cab_1s.block32_p99_us", format!("{:.2}", spike_p99));
    report.add(
        "cpu.cab_1s.block_max_over_median",
        format!(
            "{:.2}",
            if spike_med > 0.0 {
                spike_max / spike_med
            } else {
                0.0
            }
        ),
    );

    let cold = bench(
        sr,
        &vec![0.0; n],
        |_, params| {
            params.wah_sweep = 100.0;
            params.drive = 40.0;
        },
        &{
            let mut p = Params::default();
            p.wah_sweep = 100.0;
            p.drive = 40.0;
            p
        },
        None,
    );
    let decay = bench_after_impulse(sr, n);
    push_cpu(report, &mut rows, "silence_cold", cold);
    report.add("cpu.silence_decay.ns", format!("{:.1}", decay.0));
    report.add(
        "cpu.denormal_decay_over_cold",
        format!("{:.3}", if cold.0 > 0.0 { decay.0 / cold.0 } else { 0.0 }),
    );

    wavio::write_csv(
        &csv.join("cpu.csv"),
        "index,pct_realtime",
        rows.iter()
            .enumerate()
            .map(|(i, (_, pct))| (i as f64, *pct)),
    );
    plot::bar_chart(
        &plots.join("cpu.svg"),
        "Percent of 48 kHz realtime on this host (not the MPC)",
        &rows
            .iter()
            .map(|(name, pct)| (name.clone(), *pct))
            .collect::<Vec<_>>(),
    );
}

fn render_di(report: &mut Report, path: &Path, factories: &[Factory], listen: &Path) {
    let wav = match signals::read_wav(path) {
        Ok(wav) => wav,
        Err(err) => {
            report.fail("di.error", err);
            return;
        }
    };
    report.add("di.rate", format!("{:.1}", wav.rate));
    report.add("di.channels", wav.channels.len());
    let mut audio = signals::mono(&wav);
    let limit = (15.0 * f64::from(wav.rate)) as usize;
    if audio.len() > limit {
        audio.truncate(limit);
        report.add("di.trimmed_seconds", "15");
    }
    let mut engine = Engine::new(wav.rate);
    let cab = factories
        .first()
        .map(|factory| engine.load_ir(&factory.used, factory.rate));
    report.add(
        "di.input_peak_db",
        format!("{:.2}", db20(f64::from(analyze::peak(&audio)))),
    );
    report.add(
        "di.input_rms_db",
        format!("{:.2}", db20(analyze::rms(&audio))),
    );
    let dry = engine.play(&audio, &Params::default(), cab);
    let mut driven = Params::default();
    driven.drive = 60.0;
    driven.drive_blend = 100.0;
    let hot = engine.play(&audio, &driven, cab);
    guard(report, "di.cab", &dry);
    guard(report, "di.drive", &hot);
    report.add(
        "di.cab_peak_db",
        format!("{:.2}", db20(f64::from(analyze::peak(&dry)))),
    );
    report.add(
        "di.drive_peak_db",
        format!("{:.2}", db20(f64::from(analyze::peak(&hot)))),
    );
    write_take(
        report,
        &listen.join("09_di.wav"),
        wav.rate.round() as u32,
        &[audio, dry, hot],
        "DI | first cab | drive 60 + cab",
    );
}

fn load_factory(dir: &Path) -> Vec<Factory> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                })
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let Ok(wav) = signals::read_wav(&path) else {
            continue;
        };
        let full = signals::mono(&WavFile {
            rate: wav.rate,
            channels: wav.channels,
        });
        let used = signals::truncate_like_plugin(&full, wav.rate);
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("ir");
        let name = signals::display_name(file_name);
        out.push(Factory {
            slug: slug(&name),
            name,
            rate: wav.rate,
            full,
            used,
        });
    }
    out
}

fn gain_smooth_ms(sr: f32) -> f64 {
    let mut engine = Engine::new(sr);
    let mut low = Params::default();
    low.gain_db = -24.0;
    engine.reset(&low);
    let settle_n = (0.05 * f64::from(sr)) as usize;
    let mut settle = vec![0.25f32; settle_n];
    let mut settle_r = settle.clone();
    engine.process(&mut settle, &mut settle_r, &low, None);
    let mut high = low;
    high.gain_db = 24.0;
    let rise_n = (0.25 * f64::from(sr)) as usize;
    let mut rise = vec![0.25f32; rise_n];
    let mut rise_r = rise.clone();
    engine.process(&mut rise, &mut rise_r, &high, None);
    let g0 = 10f64.powf(-24.0 / 20.0);
    let g1 = 10f64.powf(24.0 / 20.0);
    let level = 0.25 * (g0 + (1.0 - 1.0 / std::f64::consts::E) * (g1 - g0));
    let sample = rise
        .iter()
        .position(|value| f64::from(*value) >= level)
        .unwrap_or(rise.len());
    sample as f64 / f64::from(sr) * 1_000.0
}

fn automation_delta(
    engine: &mut Engine,
    input: &[f32],
    fine: usize,
    coarse: usize,
    edit: impl Fn(&mut Params, f64) + Copy,
) -> f64 {
    let a = render_automation(engine, input, fine, edit);
    let b = render_automation(engine, input, coarse, edit);
    let diff = sub(&a, &b);
    db20(analyze::rms(&diff)) - db20(analyze::rms(&a).max(1e-12))
}

fn render_automation(
    engine: &mut Engine,
    input: &[f32],
    block: usize,
    edit: impl Fn(&mut Params, f64),
) -> Vec<f32> {
    let sr = engine.sr;
    let mut initial = Params::default();
    edit(&mut initial, 0.0);
    engine.reset(&initial);
    engine.process_varying(input, block, |offset| {
        let mut params = Params::default();
        edit(&mut params, offset as f64 / f64::from(sr));
        (params, None)
    })
}

struct DistortionView {
    thd: f64,
    thdn: f64,
    alias_rel_db: f64,
    alias_hz: f64,
    fundamental_db: f64,
    spectrum_db: Vec<f64>,
}

fn render_distortion(
    engine: &mut Engine,
    target_hz: f32,
    amplitude: f32,
    drive: f32,
    blend: f32,
) -> DistortionView {
    let n = 8192usize;
    let (freq, bin) = signals::coherent(engine.sr, n, target_hz);
    let mut params = Params::default();
    params.drive = drive;
    params.drive_blend = blend;
    let total = n * 3;
    let mut x = Vec::with_capacity(total);
    for i in 0..total {
        x.push(
            amplitude
                * (2.0 * std::f64::consts::PI * f64::from(freq) * i as f64 / f64::from(engine.sr))
                    .sin() as f32,
        );
    }
    let y = engine.play(&x, &params, None);
    let dist = analyze::analyze_sine(&y[n..n * 2], engine.sr, bin);
    DistortionView {
        thd: dist.thd,
        thdn: dist.thdn,
        alias_rel_db: dist.alias_rel_db,
        alias_hz: dist.alias_hz,
        fundamental_db: dist.fundamental_db,
        spectrum_db: dist.spectrum_db,
    }
}

fn guard_distortion(report: &mut Report, name: &str, dist: &DistortionView) {
    if !dist.fundamental_db.is_finite() || !dist.thd.is_finite() {
        report.fail(&format!("nan.{name}"), "non-finite distortion metric");
    }
}

fn pool_spectrum(spectrum: &[f64], sr: f32, points: usize) -> Vec<(f64, f64)> {
    let n = spectrum.len() * 2;
    let mut out = Vec::with_capacity(points);
    let bins = spectrum.len();
    let group = (bins / points).max(1);
    let mut bin = 1;
    while bin < bins {
        let end = (bin + group).min(bins);
        let db = spectrum[bin..end].iter().copied().fold(f64::MIN, f64::max);
        let hz = (bin + end) as f64 * 0.5 * f64::from(sr) / n as f64;
        if hz >= 20.0 {
            out.push((hz, db));
        }
        bin = end;
    }
    out
}

fn complex_div_db(num: &[f32], den: &[f32], sr: f64, hz: f64) -> f64 {
    let (mn, _) = analyze::dft_at(num, sr, hz);
    let (md, _) = analyze::dft_at(den, sr, hz);
    db20(mn) - db20(md.max(1e-20))
}

fn ratio_phase(num: &[f32], den: &[f32], sr: f64, hz: f64) -> f64 {
    let (_, pn) = analyze::dft_at(num, sr, hz);
    let (_, pd) = analyze::dft_at(den, sr, hz);
    pn - pd
}

/// Group delay of num/den between two close frequencies. The phase step is
/// wrapped once, which is valid while the true delay moves the phase by less
/// than half a turn across that gap.
fn group_delay_ms(num: &[f32], den: &[f32], sr: f64, hz0: f64, hz1: f64) -> f64 {
    let mut dp = ratio_phase(num, den, sr, hz1) - ratio_phase(num, den, sr, hz0);
    let pi = std::f64::consts::PI;
    while dp > pi {
        dp -= 2.0 * pi;
    }
    while dp < -pi {
        dp += 2.0 * pi;
    }
    let dw = 2.0 * pi * (hz1 - hz0) / sr;
    (-dp / dw) / sr * 1_000.0
}

fn reverse_length(seconds: f32, sr: f32) -> usize {
    ((seconds * sr * 0.5) as usize).max(1) * 2
}

fn bench(
    sr: f32,
    input: &[f32],
    setup: impl Fn(&mut Engine, &mut Params),
    params: &Params,
    ir: Option<usize>,
) -> (f64, f64) {
    let mut engine = Engine::new(sr);
    let mut params = params.clone();
    setup(&mut engine, &mut params);
    engine.block = 128;
    engine.reset(&params);
    let mut left = input.to_vec();
    let mut right = input.to_vec();
    engine.process(&mut left, &mut right, &params, ir);
    black_box(&left);
    let mut best = f64::MAX;
    for _ in 0..3 {
        left.copy_from_slice(input);
        right.copy_from_slice(input);
        let start = Instant::now();
        engine.process(&mut left, &mut right, &params, ir);
        let elapsed = start.elapsed().as_secs_f64();
        black_box(&left);
        best = best.min(elapsed);
    }
    let ns = best * 1e9 / input.len() as f64;
    let pct = ns * f64::from(sr) / 1e9 * 100.0;
    (ns, pct)
}

fn bench_after_impulse(sr: f32, n: usize) -> (f64, f64) {
    let mut engine = Engine::new(sr);
    let mut params = Params::default();
    params.wah_sweep = 100.0;
    params.drive = 40.0;
    engine.reset(&params);
    let mut tick = [1.0f32];
    let mut tick_r = [1.0f32];
    engine.process(&mut tick, &mut tick_r, &params, None);
    let zeros = vec![0.0f32; n];
    let mut best = f64::MAX;
    for _ in 0..3 {
        // Re-excite so each trial decays through denormals instead of staying at zero.
        engine.reset(&params);
        let mut tick = [1.0f32];
        let mut tick_r = [1.0f32];
        engine.process(&mut tick, &mut tick_r, &params, None);
        let mut left = zeros.clone();
        let mut right = zeros.clone();
        let start = Instant::now();
        engine.process(&mut left, &mut right, &params, None);
        best = best.min(start.elapsed().as_secs_f64());
        black_box(&left);
    }
    let ns = best * 1e9 / n as f64;
    (ns, ns * f64::from(sr) / 1e9 * 100.0)
}

/// Median block time, the pass maximum, and the 99th percentile.
///
/// Five one-second passes are timed and the pass whose maximum sits in the
/// middle of those five is kept. A single preempted block used to set the
/// maximum; a spike that is really there on every pass still does.
fn block_spike(sr: f32) -> (f64, f64, f64) {
    let mut passes = Vec::with_capacity(5);
    for _ in 0..5 {
        passes.push(block_spike_once(sr));
    }
    passes.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    passes[passes.len() / 2]
}

fn block_spike_once(sr: f32) -> (f64, f64, f64) {
    let mut engine = Engine::new(sr);
    let index = engine.load_ir(&signals::synthetic_cab(sr as usize, sr, 2), sr);
    engine.block = 32;
    let params = Params::default();
    engine.reset(&params);
    let n = sr as usize;
    let input = signals::noise(n, 0.2, 19);
    let mut left = input.clone();
    let mut right = input;
    // Warm the partition so the first timed block is not a unique case.
    engine.process(&mut left, &mut right, &params, Some(index));
    left = signals::noise(n, 0.2, 19);
    right = left.clone();
    let mut times = Vec::new();
    let mut offset = 0;
    while offset < left.len() {
        let count = 32.min(left.len() - offset);
        let start = Instant::now();
        engine.process(
            &mut left[offset..offset + count],
            &mut right[offset..offset + count],
            &params,
            Some(index),
        );
        times.push(start.elapsed().as_secs_f64() * 1e6);
        offset += count;
    }
    black_box(&left);
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = times[times.len() / 2];
    let max = times.last().copied().unwrap_or(0.0);
    let p99 = times[times.len() * 99 / 100];
    (median, max, p99)
}

fn push_cpu(report: &mut Report, rows: &mut Vec<(String, f64)>, name: &str, sample: (f64, f64)) {
    report.add(&format!("cpu.{name}.ns"), format!("{:.1}", sample.0));
    report.add(&format!("cpu.{name}.pct"), format!("{:.3}", sample.1));
    rows.push((name.to_string(), sample.1));
}

fn resample_tone(freq: f32, src_rate: f32, dst_rate: f32) -> f64 {
    let n = 8192usize;
    let (actual, _) = signals::coherent(src_rate, n, freq);
    let src = signals::coherent_sine(
        src_rate,
        n,
        ((f64::from(actual) * n as f64 / f64::from(src_rate)).round() as usize).max(1),
        1.0,
    );
    let frames =
        mpc_guitar_ir_resampled_frames(src.len() as i32, src_rate, dst_rate).max(0) as usize;
    let mut dst = vec![0.0f32; frames];
    unsafe {
        mpc_guitar_ir_resample(
            src.as_ptr(),
            src.len() as i32,
            src_rate,
            dst.as_mut_ptr(),
            frames as i32,
            dst_rate,
        );
    }
    let margin = 400.min(dst.len() / 4);
    if dst.len() <= margin * 2 {
        return -400.0;
    }
    let src_rms = analyze::rms(&src[margin..src.len() - margin]);
    let dst_rms = analyze::rms(&dst[margin..dst.len() - margin]);
    db20(dst_rms) - db20(src_rms)
}

fn write_take(report: &mut Report, path: &Path, sr: u32, parts: &[Vec<f32>], sections: &str) {
    let gap = (0.12 * f64::from(sr)) as usize;
    let audio = signals::concat(parts, gap);
    let peak = analyze::peak(&audio);
    let gain = wavio::write_listen(path, sr, &audio);
    report.add(
        &format!(
            "listen.{}",
            path.file_stem().and_then(|s| s.to_str()).unwrap_or("take")
        ),
        format!(
            "{sections}; file peak was {:.2} dBFS, WAV gain {gain:.3}",
            db20(f64::from(peak))
        ),
    );
}

fn sub(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(a, b)| a - b).collect()
}

fn guard(report: &mut Report, name: &str, audio: &[f32]) {
    if !analyze::finite(audio) {
        report.fail(&format!("nan.{name}"), "non-finite audio");
    }
}

fn hz(sr: f32) -> String {
    hz_tag(sr)
}

fn hz_tag(sr: f32) -> String {
    format!("{}", sr.round() as i32)
}

fn label_hz(hz: f32) -> String {
    if (hz - hz.round()).abs() < 0.05 {
        format!("{}", hz.round() as i32)
    } else {
        format!("{hz:.1}")
    }
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}
