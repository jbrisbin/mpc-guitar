#!/usr/bin/env python3
"""Check the native plugin's public VST parameter display contract."""

import ctypes as ct
from pathlib import Path
import struct
import sys
import unittest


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
                dispatch(effect, 2, 0, program, None, 0)  # effSetProgram
                self.assertEqual(text(7, 1), expected)

            # A legacy saved Tone=800 Hz must still select the same cutoff,
            # not be interpreted as 800 points on the new display scale.
            legacy = struct.pack("<4sIIB4sfI", b"MPCP", 1, 1, 4, b"tone", 800.0, 0)
            buffer = ct.create_string_buffer(legacy)
            self.assertEqual(dispatch(effect, 24, 0, len(legacy), buffer, 0), 1)
            self.assertEqual(text(7, 1), "39")
            self.assertAlmostEqual(effect.contents.getParameter(effect, 1), 0.3924720619, places=6)
        finally:
            dispatch(effect, 1, 0, 0, None, 0)  # effClose


if __name__ == "__main__":
    LIBRARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
