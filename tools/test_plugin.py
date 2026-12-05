#!/usr/bin/env python3
"""Check the native plugin's public VST parameters, state and transport audio."""

import ctypes as ct
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
import wave


# ABI through processReplacing, from the pinned mpc_vst2_abi.h.
class AEffect(ct.Structure):
    pass


EffectPtr = ct.POINTER(AEffect)
Dispatcher = ct.CFUNCTYPE(ct.c_ssize_t, EffectPtr, ct.c_int32, ct.c_int32,
                         ct.c_ssize_t, ct.c_void_p, ct.c_float)
SetParameter = ct.CFUNCTYPE(None, EffectPtr, ct.c_int32, ct.c_float)
GetParameter = ct.CFUNCTYPE(ct.c_float, EffectPtr, ct.c_int32)
Process = ct.CFUNCTYPE(None, EffectPtr, ct.POINTER(ct.POINTER(ct.c_float)),
                      ct.POINTER(ct.POINTER(ct.c_float)), ct.c_int32)
AEffect._fields_ = [
    ("magic", ct.c_int32), ("dispatcher", Dispatcher), ("process", ct.c_void_p),
    ("setParameter", SetParameter), ("getParameter", GetParameter),
    ("numPrograms", ct.c_int32), ("numParams", ct.c_int32),
    ("numInputs", ct.c_int32), ("numOutputs", ct.c_int32), ("flags", ct.c_int32),
    ("resvd1", ct.c_ssize_t), ("resvd2", ct.c_ssize_t),
    ("initialDelay", ct.c_int32), ("realQualities", ct.c_int32), ("offQualities", ct.c_int32),
    ("ioRatio", ct.c_float), ("object", ct.c_void_p), ("user", ct.c_void_p),
    ("uniqueID", ct.c_int32), ("version", ct.c_int32), ("processReplacing", Process),
]


class PluginDisplayTest(unittest.TestCase):
    def test_tone_scale_preserves_presets_and_existing_state(self):
        library = ct.CDLL(str(LIBRARY))
        host = Dispatcher(lambda effect, opcode, index, value, ptr, opt: 2400 if opcode == 1 else 0)
        library.VSTPluginMain.argtypes = [Dispatcher]
        library.VSTPluginMain.restype = EffectPtr
        effect = library.VSTPluginMain(host)
        self.assertTrue(effect)
        self.assertEqual(effect.contents.magic, 0x56737450)
        dispatch = effect.contents.dispatcher

        def text(opcode, index):
            buffer = ct.create_string_buffer(64)
            dispatch(effect, opcode, index, 0, buffer, 0)
            return buffer.value.decode()

        dispatch(effect, 0, 0, 0, None, 0)  # effOpen
        try:
            self.assertEqual(effect.contents.numParams, 8)
            self.assertEqual(text(8, 4), "Sensitivity")
            self.assertEqual(text(8, 5), "Sweep")
            self.assertEqual(text(7, 4), "50")
            self.assertEqual(text(7, 5), "Off")
            self.assertEqual((text(8, 6), text(8, 7)), ("Rate", "Depth"))
            self.assertEqual((text(7, 6), text(7, 7)), ("2 Hz", "Off"))
            for rate, expected in [(0, "0.25 Hz"), (11, "16 Hz"), (12, "1/1 Sync"),
                                   (14, "1/4 Sync"), (18, "1/16T Sync"), (19, "1/32 Sync")]:
                effect.contents.setParameter(effect, 6, rate / 19)
                self.assertEqual(text(7, 6), expected)
            for value, expected in [(0.000001, "<1"), (0.004, "<1"), (0.5, "50"), (1, "100"), (0, "Off")]:
                effect.contents.setParameter(effect, 5, value)
                self.assertEqual(text(7, 5), expected)
            for normalised, expected in [(0, "0"), (.25, "25"), (.5, "50"),
                                         (.75, "75"), (1, "100"),
                                         (.504, "50"), (.506, "51")]:
                with self.subTest(tone_position=normalised):
                    effect.contents.setParameter(effect, 1, normalised)
                    self.assertEqual(text(7, 1), expected)  # effGetParamDisplay
                    self.assertAlmostEqual(effect.contents.getParameter(effect, 1), normalised)
            self.assertEqual(text(6, 1), "")  # No misleading Hz label on the 0–100 scale.
            self.assertEqual((text(7, 0), text(6, 0)), ("0.0", "dB"))
            self.assertEqual((text(7, 2), text(6, 2)), ("100", "%"))  # Loads fully wet.
            self.assertEqual(text(8, 3), "Cab")  # effGetParamName
            effect.contents.setParameter(effect, 3, 0.0)
            self.assertEqual(text(7, 3), "Direct")  # Index 0 is always the no-IR choice.
            for program, expected in [(0, "100"), (1, "61"), (2, "39")]:
                effect.contents.setParameter(effect, 4, 0.9)
                effect.contents.setParameter(effect, 5, 0.8)
                effect.contents.setParameter(effect, 6, 0.9)
                effect.contents.setParameter(effect, 7, 0.8)
                dispatch(effect, 2, 0, program, None, 0)  # effSetProgram
                self.assertEqual(text(7, 1), expected)
                self.assertEqual(text(7, 4), "50")
                self.assertEqual(text(7, 5), "Off")
                self.assertEqual((text(7, 6), text(7, 7)), ("2 Hz", "Off"))

            # New state preserves both wah values rather than restoring defaults.
            effect.contents.setParameter(effect, 4, 0.73)
            effect.contents.setParameter(effect, 5, 0.42)
            effect.contents.setParameter(effect, 6, 14 / 19)
            effect.contents.setParameter(effect, 7, 0.67)
            data = ct.c_void_p()
            size = dispatch(effect, 23, 0, 0, ct.byref(data), 0)
            saved = ct.create_string_buffer(ct.string_at(data, size))
            dispatch(effect, 2, 0, 0, None, 0)
            self.assertEqual(dispatch(effect, 24, 0, size, saved, 0), 1)
            self.assertAlmostEqual(effect.contents.getParameter(effect, 4), 0.73)
            self.assertAlmostEqual(effect.contents.getParameter(effect, 5), 0.42)
            self.assertEqual(text(7, 6), "1/4 Sync")
            self.assertEqual(text(7, 7), "67")

            # A legacy saved Tone=800 Hz must still select the same cutoff,
            # not be interpreted as 800 points on the new display scale. Load
            # into an active wah: missing parameters must become safely Off.
            legacy = struct.pack("<4sIIB4sfI", b"MPCP", 1, 1, 4, b"tone", 800.0, 0)
            buffer = ct.create_string_buffer(legacy)
            self.assertEqual(dispatch(effect, 24, 0, len(legacy), buffer, 0), 1)
            self.assertEqual(text(7, 1), "39")
            self.assertAlmostEqual(effect.contents.getParameter(effect, 1), 0.3924720619, places=6)
            self.assertEqual(text(7, 4), "50")
            self.assertEqual(text(7, 5), "Off")
            self.assertEqual((text(7, 6), text(7, 7)), ("2 Hz", "Off"))

            # Legacy v2 chunks include normalised values but no wah controls.
            effect.contents.setParameter(effect, 4, 0.1)
            effect.contents.setParameter(effect, 5, 1.0)
            effect.contents.setParameter(effect, 7, 1.0)
            legacy = struct.pack("<4sIIB4sffI", b"MPCP", 2, 1, 4, b"tone", 800.0, 0.3924720619, 0)
            buffer = ct.create_string_buffer(legacy)
            self.assertEqual(dispatch(effect, 24, 0, len(legacy), buffer, 0), 1)
            self.assertEqual((text(7, 4), text(7, 5)), ("50", "Off"))
            self.assertEqual((text(7, 6), text(7, 7)), ("2 Hz", "Off"))

            # Touch Wah 1.3.2 v2 state: retain its wah, default missing tremolo Off.
            effect.contents.setParameter(effect, 7, 1.0)
            legacy = (struct.pack("<4sII", b"MPCP", 2, 1) + bytes([9]) + b"wah_sweep"
                      + struct.pack("<ffI", 42.0, 0.42, 0))
            buffer = ct.create_string_buffer(legacy)
            self.assertEqual(dispatch(effect, 24, 0, len(legacy), buffer, 0), 1)
            self.assertEqual(text(7, 5), "42")
            self.assertEqual((text(7, 6), text(7, 7)), ("2 Hz", "Off"))
            effect.contents.setParameter(effect, 7, 0.000001)
            self.assertEqual(text(7, 7), "<1")
        finally:
            dispatch(effect, 1, 0, 0, None, 0)  # effClose


class VstTimeInfo(ct.Structure):
    _fields_ = [(name, ct.c_double) for name in (
        "samplePos", "sampleRate", "nanoSeconds", "ppqPos", "tempo", "barStartPos",
        "cycleStartPos", "cycleEndPos")] + [(name, ct.c_int32) for name in (
        "timeSigNumerator", "timeSigDenominator", "smpteOffset", "smpteFrameRate",
        "samplesToNextClock", "flags")]


PLAYING, PPQ_VALID, TEMPO_VALID = 1 << 1, 1 << 9, 1 << 10
RUNNING = PLAYING | PPQ_VALID | TEMPO_VALID


class TremoloTest(unittest.TestCase):
    """Controlled host inputs exercise the real SDK -> C++ -> Rust audio path."""

    def setUp(self):
        self.library = ct.CDLL(str(LIBRARY))
        self.time = VstTimeInfo()
        self.has_time = True

        def host(effect, opcode, index, value, ptr, opt):
            if opcode == 1:
                return 2400
            if opcode == 7 and self.has_time:  # audioMasterGetTime
                return ct.addressof(self.time)
            return 0

        self.host = Dispatcher(host)
        self.library.VSTPluginMain.argtypes = [Dispatcher]
        self.library.VSTPluginMain.restype = EffectPtr
        self.effect = self.library.VSTPluginMain(self.host)
        self.dispatch = self.effect.contents.dispatcher
        self.dispatch(self.effect, 0, 0, 0, None, 0)

    def tearDown(self):
        self.dispatch(self.effect, 1, 0, 0, None, 0)

    def render(self, rate, depth, transport, blocks=(127,), sr=44100, mix=1, inplace=True,
               automation=None):
        self.dispatch(self.effect, 12, 0, 0, None, 0)  # suspend
        self.dispatch(self.effect, 10, 0, 0, None, sr)
        self.dispatch(self.effect, 11, 0, 512, None, 0)
        for index, value in [(0, .5), (1, 1), (2, mix), (3, 0), (4, .5),
                             (5, 0), (6, rate / 19), (7, depth)]:
            self.effect.contents.setParameter(self.effect, index, value)
        self.dispatch(self.effect, 12, 0, 1, None, 0)  # prepare + reset
        left, right = [], []
        timeline = []
        b = 0
        for segment, (frames, ppq, bpm, flags) in enumerate(transport):
            for index, value in (automation or {}).get(segment, []):
                self.effect.contents.setParameter(self.effect, index, value)
            self.time.ppqPos, self.time.tempo, self.time.flags = ppq, bpm, flags
            self.time.sampleRate = sr
            self.time.samplePos = len(left)
            offset = 0
            while offset < frames:
                count = min(blocks[b % len(blocks)], frames - offset)
                self.time.ppqPos = ppq + offset * bpm / (60 * sr) if flags & PLAYING else ppq
                l = (ct.c_float * count)(*([0.2] * count))
                r = (ct.c_float * count)(*([-0.37] * count))
                inputs = (ct.POINTER(ct.c_float) * 2)(l, r)
                ol, or_ = (l, r) if inplace else ((ct.c_float * count)(), (ct.c_float * count)())
                outputs = (ct.POINTER(ct.c_float) * 2)(ol, or_)
                self.effect.contents.processReplacing(self.effect, inputs, outputs, count)
                left.extend(ol)
                right.extend(or_)
                timeline.append((count, self.time.ppqPos, bpm, flags))
                offset += count
                b += 1
        return left, right, timeline

    def assert_envelope(self, rendered, frequency=None, beats=None, depth=1, sr=44100, mix=1):
        left, right, timeline = rendered
        self.assertTrue(all(math.isfinite(v) for v in left + right))
        # Independent per-sample cosine reference, with a 2 ms de-click pole.
        # This detects tempo-only sync, ignored PPQ, wrong beat units, lost
        # stereo polarity, modulation of the dry path and block-rate LFO steps.
        coefficient = 1 - math.exp(-1 / (.002 * sr))
        gain, sample, errors = 1.0, 0, []
        for count, ppq, bpm, flags in timeline:
            valid = self.has_time and flags & RUNNING == RUNNING and math.isfinite(ppq) and math.isfinite(bpm) and bpm > 0
            for i in range(count):
                if frequency is not None:
                    cycles = sample * frequency / sr
                    amount = depth
                elif valid:
                    cycles = (ppq + i * bpm / (60 * sr)) / beats
                    amount = depth
                else:
                    cycles, amount = 0, 0
                target = 1 - amount * (1 - math.cos(2 * math.pi * cycles)) / 2
                gain += coefficient * (target - gain)
                if sample >= 16:  # The pre-existing tone filter's DC startup has settled.
                    errors += [abs(left[sample] - .2 * (1 - mix + mix * gain)),
                               abs(right[sample] + .37 * (1 - mix + mix * gain))]
                sample += 1
        self.assertLess(max(errors), 3e-6)

    def test_sync_follows_position_tempo_seeks_wraps_and_stop(self):
        # Arbitrary initial position, tempo change, backward loop-like wrap,
        # forward seek, negative pre-roll, stop, missing PPQ/tempo, then resume.
        transport = [(12001, .371, 93, RUNNING), (11337, 1.8, 147, RUNNING),
                     (7001, .125, 147, RUNNING), (4099, 11.73, 81, RUNNING),
                     (3011, -.39, 81, RUNNING), (2049, 2.5, 81, PPQ_VALID | TEMPO_VALID),
                     (2049, 2.5, 81, PLAYING | TEMPO_VALID),
                     (2049, 2.5, 81, PLAYING | PPQ_VALID),
                     (2053, 2.37, 117, RUNNING)]
        for rate, beats in enumerate([4, 2, 1, .5, 1/3, .25, 1/6, .125], start=12):
            with self.subTest(rate=rate):
                rendered = self.render(rate, .83, transport, (32, 173, 512, 1))
                self.assert_envelope(rendered,
                                     beats=beats, depth=.83)
                varied = self.render(rate, .83, transport, (97, 511), inplace=False)
                for a, b in zip(rendered[:2], varied[:2]):
                    self.assertLess(max(abs(x-y) for x, y in zip(a, b)), 1e-6)
        self.assert_envelope(self.render(14, .83, transport, sr=48000), beats=1, depth=.83, sr=48000)
        for bpm, ppq in [(0, 1), (-20, 1), (math.nan, 1), (math.inf, 1), (120, math.nan)]:
            self.assert_envelope(self.render(14, 1, [(2000, ppq, bpm, RUNNING)]), beats=1)
        self.has_time = False
        self.assert_envelope(self.render(14, 1, [(2000, .37, 120, RUNNING)]), beats=1)

    def test_free_ignores_transport_and_block_size(self):
        transport = [(15000, 1.27, 93, RUNNING), (17000, -2.1, 171, 0),
                     (11000, 27.1, 47, RUNNING)]
        for sr in (44100, 48000):
            for rate, hz in [(0, .25), (5, 2), (11, 16)]:
                self.has_time = True
                reference = self.render(rate, .71, transport, (512,), sr)
                self.assert_envelope(reference, frequency=hz, depth=.71, sr=sr)
                self.has_time = False
                varied = self.render(rate, .71, transport, (1, 97, 32, 511), sr, inplace=False)
                self.assertLess(max(abs(a-b) for a, b in zip(reference[0], varied[0])), 1e-6)
                self.assertLess(max(abs(a-b) for a, b in zip(reference[1], varied[1])), 1e-6)

    def test_depth_zero_and_dry_mix_bypass(self):
        transport = [(24000, .37, 107, RUNNING)]
        off = self.render(5, 0, transport)
        synced_off = self.render(19, 0, transport)
        self.assertEqual(off[:2], synced_off[:2])
        for mix in (0, .37, 1):
            self.assert_envelope(self.render(14, 1, transport, mix=mix), beats=1, mix=mix)
        # Automation from active full-depth to Off must fade, then become exact
        # bypass without a reset, regardless of switching into a synced Rate.
        automated = self.render(5, 1, transport * 2, automation={1: [(6, 18/19), (7, 0)]})
        self.assertEqual(automated[0][-2000:], off[0][-2000:])
        self.assertEqual(automated[1][-2000:], off[1][-2000:])


def probe(library_path, chunk_hex, select):
    """Run in a fresh process (MPC_PLUGIN_FOLDER is read once per process).
    Prints the Cab choices, the selected choice, and the saved state chunk."""
    library = ct.CDLL(library_path)
    host = Dispatcher(lambda effect, opcode, index, value, ptr, opt: 2400 if opcode == 1 else 0)
    library.VSTPluginMain.argtypes = [Dispatcher]
    library.VSTPluginMain.restype = EffectPtr
    effect = library.VSTPluginMain(host)
    dispatch = effect.contents.dispatcher

    def display():
        buffer = ct.create_string_buffer(64)
        dispatch(effect, 7, 3, 0, buffer, 0)  # effGetParamDisplay
        return buffer.value.decode()

    dispatch(effect, 0, 0, 0, None, 0)  # effOpen
    if chunk_hex:
        chunk = ct.create_string_buffer(bytes.fromhex(chunk_hex))
        dispatch(effect, 24, 0, len(chunk.raw) - 1, chunk, 0)  # effSetChunk
    selected = display()
    # Choices are evenly spaced in 0..1, so a fine sweep finds each one in order.
    choices = []
    for step in range(2001):
        effect.contents.setParameter(effect, 3, step / 2000)
        if not choices or choices[-1] != display():
            choices.append(display())
    if select:
        effect.contents.setParameter(effect, 3, choices.index(select) / (len(choices) - 1))
    data = ct.c_void_p()
    size = dispatch(effect, 23, 0, 0, ct.byref(data), 0)  # effGetChunk
    saved = ct.string_at(data, size).hex()
    dispatch(effect, 1, 0, 0, None, 0)  # effClose
    print(json.dumps({"choices": choices, "selected": selected, "chunk": saved}))


def write_ir(path, frames=2000, rate=48000):
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(b"".join(struct.pack("<h", int(20000 * math.exp(-n / 300.0) * math.cos(n)))
                               for n in range(frames)))


class UserIrTest(unittest.TestCase):
    """User IRs in Content/IRs/ load without a rebuild and survive list changes."""

    def run_plugin(self, folder, chunk="", select=""):
        env = dict(os.environ, MPC_PLUGIN_FOLDER=str(folder))
        out = subprocess.run([sys.executable, __file__, "--probe", str(LIBRARY), chunk, select],
                             env=env, check=True, capture_output=True, text=True).stdout
        return json.loads(out)

    def test_user_irs_are_listed_skipped_and_restored_by_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            empty = self.run_plugin(folder)
            self.assertEqual(empty["choices"][0], "Direct")
            factory = empty["choices"][1:]

            irs = folder / "Content" / "IRs"
            irs.mkdir(parents=True)
            write_ir(irs / "02 - Zeta.wav")
            write_ir(irs / "01_Alpha.WAV", rate=44100)
            write_ir(irs / "Long.wav", frames=150000)  # truncated to 1 s; sorts after digits
            (irs / "._Zeta.wav").write_bytes(b"\0" * 64)  # macOS metadata: ignored
            (irs / "broken.wav").write_bytes(b"not a wav file")  # unreadable: skipped
            (irs / "notes.txt").write_text("ignored")

            first = self.run_plugin(folder, select="Zeta")
            self.assertEqual(first["choices"], ["Direct", *factory, "Alpha", "Zeta", "Long"])

            # Adding a file before Zeta moves its index; the project still finds it.
            write_ir(irs / "00 - Aardvark.wav")
            moved = self.run_plugin(folder, chunk=first["chunk"])
            self.assertEqual(moved["choices"], ["Direct", *factory, "Aardvark", "Alpha", "Zeta", "Long"])
            self.assertEqual(moved["selected"], "Zeta")

            # If the saved IR is gone, the saved index is kept.
            (irs / "02 - Zeta.wav").unlink()
            gone = self.run_plugin(folder, chunk=first["chunk"])
            self.assertEqual(gone["selected"], gone["choices"][first["choices"].index("Zeta")])


if __name__ == "__main__":
    if sys.argv[1:2] == ["--probe"]:
        probe(*sys.argv[2:5])
        sys.exit(0)
    LIBRARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
