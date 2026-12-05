#!/usr/bin/env python3
"""Check the native plugin's public VST parameter display contract."""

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


# Only the ABI prefix needed for parameter access, from mpc_vst2_abi.h.
class AEffect(ct.Structure):
    pass


EffectPtr = ct.POINTER(AEffect)
Dispatcher = ct.CFUNCTYPE(ct.c_ssize_t, EffectPtr, ct.c_int32, ct.c_int32,
                         ct.c_ssize_t, ct.c_void_p, ct.c_float)
SetParameter = ct.CFUNCTYPE(None, EffectPtr, ct.c_int32, ct.c_float)
GetParameter = ct.CFUNCTYPE(ct.c_float, EffectPtr, ct.c_int32)
AEffect._fields_ = [
    ("magic", ct.c_int32), ("dispatcher", Dispatcher), ("process", ct.c_void_p),
    ("setParameter", SetParameter), ("getParameter", GetParameter),
    ("numPrograms", ct.c_int32), ("numParams", ct.c_int32),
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
            self.assertEqual(effect.contents.numParams, 6)
            self.assertEqual(text(8, 4), "Sensitivity")
            self.assertEqual(text(8, 5), "Sweep")
            self.assertEqual(text(7, 4), "50")
            self.assertEqual(text(7, 5), "Off")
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
                dispatch(effect, 2, 0, program, None, 0)  # effSetProgram
                self.assertEqual(text(7, 1), expected)
                self.assertEqual(text(7, 4), "50")
                self.assertEqual(text(7, 5), "Off")

            # New state preserves both wah values rather than restoring defaults.
            effect.contents.setParameter(effect, 4, 0.73)
            effect.contents.setParameter(effect, 5, 0.42)
            data = ct.c_void_p()
            size = dispatch(effect, 23, 0, 0, ct.byref(data), 0)
            saved = ct.create_string_buffer(ct.string_at(data, size))
            dispatch(effect, 2, 0, 0, None, 0)
            self.assertEqual(dispatch(effect, 24, 0, size, saved, 0), 1)
            self.assertAlmostEqual(effect.contents.getParameter(effect, 4), 0.73)
            self.assertAlmostEqual(effect.contents.getParameter(effect, 5), 0.42)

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

            # Legacy v2 chunks include normalised values but no wah controls.
            effect.contents.setParameter(effect, 4, 0.1)
            effect.contents.setParameter(effect, 5, 1.0)
            legacy = struct.pack("<4sIIB4sffI", b"MPCP", 2, 1, 4, b"tone", 800.0, 0.3924720619, 0)
            buffer = ct.create_string_buffer(legacy)
            self.assertEqual(dispatch(effect, 24, 0, len(legacy), buffer, 0), 1)
            self.assertEqual((text(7, 4), text(7, 5)), ("50", "Off"))
        finally:
            dispatch(effect, 1, 0, 0, None, 0)  # effClose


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
