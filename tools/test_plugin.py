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
    def test_chain_touch_targets_cover_the_artwork_above_all_labels(self):
        # Hardware focus does not establish touch pass-through. Keep each
        # complete button rectangle above its captions and value labels.
        skin = Path(__file__).resolve().parents[1] / "plugins/MPC Guitar/skins/TUI.json"
        page = json.loads(skin.read_text())["pageData"]
        definitions = {entry["key"]: entry["value"] for entry in
                       page["componentDefinitions"]["localComponentDefinitions"]}
        definitions["CHAIN"] = next(tab["componentDefinition"] for tab in
                                    page["tabs"] if tab["tabName"] == "CHAIN")
        for name, count in [("chainTrem", 1), ("chainReverse", 1),
                            ("chainOrder", 2), ("CHAIN", 5)]:
            entries = definitions[name]["componentsData"]
            buttons = [entry for entry in entries if
                       entry["componentData"]["type"] == "Button" and
                       not entry["componentData"]["name"].endswith(" touch target")]
            targets = entries[-count:]
            self.assertEqual(len(buttons), count)
            for button, target in zip(buttons, targets):
                with self.subTest(component=button["componentData"]["name"]):
                    self.assertEqual(target["componentData"]["type"], "Button")
                    self.assertEqual(target["bounds"]["bounds"], button["bounds"]["bounds"])
                    original = button["componentData"]["data"]
                    overlay = target["componentData"]["data"]
                    for key in ("buttonId", "numButtonsInGroup", "handleName", "gestureBehaviour"):
                        self.assertEqual(overlay[key], original[key])
                    self.assertEqual(overlay["onImage"], overlay["offImage"])
                    self.assertTrue((skin.parent / overlay["onImage"]).exists())

    def test_page_labels_do_not_use_an_unbound_component_handle(self):
        # Device photos show root Text labels missing while the same label
        # type renders inside a parameter-bound component. Data exists only
        # inside a custom component; page-level labels need a real binding.
        skin = Path(__file__).resolve().parents[1] / "plugins/MPC Guitar/skins/TUI.json"
        page = json.loads(skin.read_text())["pageData"]
        for tab in page["tabs"]:
            for entry in tab["componentDefinition"]["componentsData"]:
                component = entry["componentData"]
                if component["type"] == "Label":
                    remap = {m["key"]: m["value"] for m in entry["handle remapping"]["map"]}
                    handle = component["data"]["handleName"]
                    with self.subTest(tab=tab["tabName"], label=component["name"]):
                        self.assertNotEqual(remap.get(handle, handle), "Data")

    def test_custom_skin_components_have_required_handle_payload(self):
        # The firmware rejects the whole skin if a custom-component instance
        # omits handleName (SDK ui-reference section 4.4). JSON validity and
        # host_sim do not exercise the firmware's required-field parser.
        skin = Path(__file__).resolve().parents[1] / "plugins/MPC Guitar/skins/TUI.json"
        page = json.loads(skin.read_text())["pageData"]
        custom = {entry["key"] for entry in
                  page["componentDefinitions"]["localComponentDefinitions"]}
        pending = [page]
        while pending:
            node = pending.pop()
            if isinstance(node, list):
                pending.extend(node)
            elif isinstance(node, dict):
                component = node.get("componentData", {})
                if component.get("type") in custom:
                    with self.subTest(component=component["name"]):
                        self.assertEqual(component["data"].get("version"), 1)
                        self.assertIsInstance(component["data"].get("handleName"), str)
                        self.assertTrue(component["data"]["handleName"])
                pending.extend(node.values())

    def test_choice_detent_lands_on_the_adjacent_choice(self):
        # The MPC ignores VST step flags. replacementStrings is what makes one
        # Q-Link click equal one choice: the host sets k/(N-1).
        skin = Path(__file__).resolve().parents[1] / "plugins/MPC Guitar/skins/TUI.json"
        replacements = {entry["key"]: entry["value"] for entry in
                        json.loads(skin.read_text())["pageData"]["replacementStrings"]}
        library = ct.CDLL(str(LIBRARY))
        host = Dispatcher(lambda effect, opcode, index, value, ptr, opt: 2400 if opcode == 1 else 0)
        library.VSTPluginMain.argtypes = [Dispatcher]
        library.VSTPluginMain.restype = EffectPtr
        effect = library.VSTPluginMain(host)
        dispatch = effect.contents.dispatcher

        def display(index):
            buffer = ct.create_string_buffer(64)
            dispatch(effect, 7, index, 0, buffer, 0)
            return buffer.value.decode()

        class Properties(ct.Structure):
            _fields_ = [("stepFloat", ct.c_float), ("smallStepFloat", ct.c_float),
                        ("largeStepFloat", ct.c_float), ("label", ct.c_char * 64),
                        ("flags", ct.c_int32), ("minInteger", ct.c_int32),
                        ("maxInteger", ct.c_int32), ("stepInteger", ct.c_int32),
                        ("largeStepInteger", ct.c_int32), ("shortLabel", ct.c_char * 8),
                        ("displayIndex", ct.c_int16), ("category", ct.c_int16),
                        ("numParametersInCategory", ct.c_int16), ("reserved", ct.c_int16),
                        ("categoryLabel", ct.c_char * 24), ("future", ct.c_char * 16)]

        dispatch(effect, 0, 0, 0, None, 0)
        try:
            # Gain stays continuous: a fractional knob position is kept.
            effect.contents.setParameter(effect, 0, 0.33)
            self.assertAlmostEqual(effect.contents.getParameter(effect, 0), 0.33, places=5)
            gain = Properties()
            self.assertEqual(dispatch(effect, 56, 0, 0, ct.byref(gain), 0), 1)
            self.assertEqual(gain.flags & (1 << 3), 0)

            for index, key in [(3, "Parameter 3"), (6, "Parameter 6"), (8, "Parameter 8"),
                               (12, "Parameter 12"), (16, "Parameter 16")]:
                choices = replacements[key]
                count = len(choices)
                self.assertGreaterEqual(count, 2)
                props = Properties()
                self.assertEqual(dispatch(effect, 56, index, 0, ct.byref(props), 0), 1)
                self.assertEqual(props.flags & ((1 << 1) | (1 << 3)), (1 << 1) | (1 << 3))
                self.assertEqual((props.minInteger, props.maxInteger, props.stepInteger), (0, count - 1, 1))
                for choice in range(count):
                    position = choice / (count - 1)
                    effect.contents.setParameter(effect, index, position)
                    self.assertEqual(display(index), choices[choice])
                    self.assertAlmostEqual(effect.contents.getParameter(effect, index), position, places=5)
                    if choice + 1 < count:
                        effect.contents.setParameter(effect, index, (choice + 1) / (count - 1))
                        self.assertEqual(display(index), choices[choice + 1])
                        effect.contents.setParameter(effect, index, position)
                        self.assertEqual(display(index), choices[choice])

            # One published drive model: every knob position is Soft, and the
            # skin does not invent a second step.
            self.assertNotIn("Parameter 15", replacements)
            for position in (0.0, 0.5, 1.0):
                effect.contents.setParameter(effect, 15, position)
                self.assertEqual(display(15), "Soft")
                self.assertAlmostEqual(effect.contents.getParameter(effect, 15), position, places=5)
        finally:
            dispatch(effect, 1, 0, 0, None, 0)

    def test_user_irs_rewrite_the_installed_cab_step_list(self):
        source = Path(__file__).resolve().parents[1] / "plugins/MPC Guitar/skins/TUI.json"
        with tempfile.TemporaryDirectory() as folder:
            skin = Path(folder) / "TUI.json"
            page = json.loads(source.read_text())
            for entry in page["pageData"]["replacementStrings"]:
                if entry["key"] == "Parameter 3":
                    entry["value"] = ["Direct", "Stale"]
            skin.write_text(json.dumps(page))
            os.environ["MPC_GUITAR_SKIN"] = str(skin)
            try:
                library = ct.CDLL(str(LIBRARY))
                host = Dispatcher(lambda effect, opcode, index, value, ptr, opt: 2400 if opcode == 1 else 0)
                library.VSTPluginMain.argtypes = [Dispatcher]
                library.VSTPluginMain.restype = EffectPtr
                effect = library.VSTPluginMain(host)
                dispatch = effect.contents.dispatcher
                dispatch(effect, 1, 0, 0, None, 0)
            finally:
                os.environ.pop("MPC_GUITAR_SKIN", None)
            updated = {entry["key"]: entry["value"] for entry in
                       json.loads(skin.read_text())["pageData"]["replacementStrings"]}
            factory = json.loads(source.read_text())["pageData"]["replacementStrings"]
            expected = next(entry["value"] for entry in factory if entry["key"] == "Parameter 3")
            self.assertEqual(updated["Parameter 3"], expected)
            self.assertEqual(updated["Parameter 16"], ["Clean", "Driven"])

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
            self.assertEqual(effect.contents.numParams, 17)
            self.assertEqual([text(8, i) for i in (13, 14)], ["Drive", "Blend"])
            self.assertEqual([text(7, i) for i in (13, 14)], ["Off", "100"])
            self.assertEqual([text(8, i) for i in (15, 16)], ["Model", "Lows"])
            self.assertEqual([text(7, i) for i in (15, 16)], ["Soft", "Clean"])
            self.assertEqual((text(8, 12), text(7, 12)), ("Trem Position", "Before echo"))
            self.assertEqual(text(8, 4), "Sensitivity")
            self.assertEqual(text(8, 5), "Sweep")
            self.assertEqual(text(7, 4), "50")
            self.assertEqual(text(7, 5), "Off")
            self.assertEqual((text(8, 6), text(8, 7)), ("Rate", "Depth"))
            self.assertEqual((text(7, 6), text(7, 7)), ("2 Hz", "Off"))
            self.assertEqual([text(8, i) for i in range(8, 12)], ["Time", "Repeats", "Duck", "Echo Level"])
            self.assertEqual([text(7, i) for i in range(8, 12)], ["450 ms", "35", "50", "Off"])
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
                effect.contents.setParameter(effect, 11, 0.8)
                effect.contents.setParameter(effect, 12, 1)
                effect.contents.setParameter(effect, 13, 0.8)
                effect.contents.setParameter(effect, 14, 0.3)
                dispatch(effect, 2, 0, program, None, 0)  # effSetProgram
                self.assertEqual(text(7, 1), expected)
                self.assertEqual(text(7, 4), "50")
                self.assertEqual(text(7, 5), "Off")
                self.assertEqual((text(7, 6), text(7, 7)), ("2 Hz", "Off"))
                self.assertEqual(text(7, 11), "Off")
                self.assertEqual(text(7, 12), "Before echo")
                self.assertEqual([text(7, i) for i in (13, 14)], ["Off", "100"])
                self.assertEqual([text(7, i) for i in (15, 16)], ["Soft", "Clean"])

            # New state preserves both wah values rather than restoring defaults.
            effect.contents.setParameter(effect, 4, 0.73)
            effect.contents.setParameter(effect, 5, 0.42)
            effect.contents.setParameter(effect, 6, 14 / 19)
            effect.contents.setParameter(effect, 7, 0.67)
            for i, value in enumerate([19 / 23, .61, .72, .83], start=8):
                effect.contents.setParameter(effect, i, value)
            effect.contents.setParameter(effect, 12, 1)
            effect.contents.setParameter(effect, 13, .6)
            effect.contents.setParameter(effect, 14, .45)
            effect.contents.setParameter(effect, 16, 1)
            data = ct.c_void_p()
            size = dispatch(effect, 23, 0, 0, ct.byref(data), 0)
            saved = ct.create_string_buffer(ct.string_at(data, size))
            dispatch(effect, 2, 0, 0, None, 0)
            self.assertEqual(dispatch(effect, 24, 0, size, saved, 0), 1)
            self.assertAlmostEqual(effect.contents.getParameter(effect, 4), 0.73)
            self.assertAlmostEqual(effect.contents.getParameter(effect, 5), 0.42)
            self.assertEqual(text(7, 6), "1/4 Sync")
            self.assertEqual(text(7, 7), "67")
            self.assertEqual([text(7, i) for i in range(8, 12)], ["1/8D Sync", "61", "72", "83"])
            self.assertEqual(text(7, 12), "After echo")
            self.assertEqual([text(7, i) for i in (13, 14)], ["60", "45"])
            self.assertEqual(text(7, 16), "Driven")

            # A chunk from before Model/Lows existed must not keep a live Driven setting.
            effect.contents.setParameter(effect, 16, 1)
            self.assertEqual(text(7, 16), "Driven")
            drive_only = (struct.pack("<4sII", b"MPCP", 2, 1)
                          + bytes([5]) + b"drive" + struct.pack("<ffI", 40.0, 0.4, 0))
            buffer = ct.create_string_buffer(drive_only)
            self.assertEqual(dispatch(effect, 24, 0, len(drive_only), buffer, 0), 1)
            self.assertEqual(text(7, 13), "40")
            self.assertEqual([text(7, i) for i in (15, 16)], ["Soft", "Clean"])

            # A 1.5.0-shaped chunk must restore the original order even if
            # this instance is already using the new routing option.
            entries = [(b"reverse_level", 63.0, .63), (b"trem_depth", 71.0, .71)]
            legacy_route = (struct.pack("<4sII", b"MPCP", 2, len(entries))
                            + b"".join(bytes([len(key)]) + key + struct.pack("<ff", plain, norm)
                                       for key, plain, norm in entries) + struct.pack("<I", 0))
            buffer = ct.create_string_buffer(legacy_route)
            self.assertEqual(dispatch(effect, 24, 0, len(legacy_route), buffer, 0), 1)
            self.assertEqual(text(7, 12), "Before echo")
            self.assertEqual((text(7, 7), text(7, 11)), ("71", "63"))
            self.assertEqual([text(7, i) for i in (13, 14)], ["Off", "100"])  # 1.6 states: no drive
            self.assertEqual([text(7, i) for i in (15, 16)], ["Soft", "Clean"])

            # A genuine 1.4.0-shaped chunk retains tremolo and clears reverse,
            # even when loaded into an instance with the echo already active.
            legacy_trem = struct.pack("<4sII", b"MPCP", 2, 1) + bytes([10]) + b"trem_depth" + struct.pack("<ffI", 67.0, .67, 0)
            buffer = ct.create_string_buffer(legacy_trem)
            self.assertEqual(dispatch(effect, 24, 0, len(legacy_trem), buffer, 0), 1)
            self.assertEqual(text(7, 7), "67")
            self.assertEqual([text(7, i) for i in range(8, 12)], ["450 ms", "35", "50", "Off"])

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


class ReverseTest(unittest.TestCase):
    """Public-host audio checks; no dependency on Rust's private state/layout."""

    setUp = TremoloTest.setUp
    tearDown = TremoloTest.tearDown

    def render(self, left, right, timeline, repeats=0, duck=0, level=1, mix=1,
               sr=48000, blocks=(127,), inplace=True, extra=(), automation=None):
        self.dispatch(self.effect, 12, 0, 0, None, 0)
        self.dispatch(self.effect, 10, 0, 0, None, sr)
        self.dispatch(self.effect, 11, 0, 512, None, 0)
        for index, value in [(0, .5), (1, 1), (2, mix), (3, 0), (4, .5), (5, 0),
                             (6, 5/19), (7, 0), (9, repeats), (10, duck), (11, level),
                             (12, 0), *extra]:
            self.effect.contents.setParameter(self.effect, index, value)
        self.dispatch(self.effect, 12, 0, 1, None, 0)
        result = [[], []]
        offset = block = 0
        for segment, (frames, time, bpm, flags, ppq) in enumerate(timeline):
            for index, value in (automation or {}).get(segment, ()):
                self.effect.contents.setParameter(self.effect, index, value)
            self.effect.contents.setParameter(self.effect, 8, time / 23)
            self.has_time = flags is not None
            self.time.tempo, self.time.flags, self.time.ppqPos = bpm, flags or 0, ppq
            end = offset + frames
            while offset < end:
                count = min(blocks[block % len(blocks)], end - offset)
                inputs = [(ct.c_float * count)(*samples[offset:offset+count]) for samples in (left, right)]
                outputs = inputs if inplace else [(ct.c_float * count)(), (ct.c_float * count)()]
                pointers = ct.POINTER(ct.c_float) * 2
                self.effect.contents.processReplacing(self.effect, pointers(*inputs), pointers(*outputs), count)
                for ch in range(2):
                    result[ch].extend(outputs[ch])
                offset += count
                block += 1
        self.assertEqual(offset, len(left))
        return result

    def assert_audio_equal(self, actual, expected, tolerance=2e-6):
        for ch in range(2):
            self.assertLess(max(abs(a-b) for a, b in zip(actual[ch], expected[ch])), tolerance)

    def test_reverse_order_windows_dark_filter_and_immediate_path(self):
        # Asymmetric rising saws expose forward playback, crossfeed and wrong
        # slice origins. Reference uses absolute grain boundaries, not read heads.
        for sr in (44100, 48000):
            count = sr // 2
            left = [.2 * ((i % 1279) / 1279) for i in range(count)]
            right = [-.13 * ((i % 773) / 773) for i in range(count)]
            timeline = [(count, 2, 120, RUNNING, .37)]  # 100 ms
            extra = [(7, .73)]  # Echo must capture AFTER active tremolo.
            off = self.render(left, right, timeline, level=0, sr=sr, extra=extra)
            on = self.render(left, right, timeline, sr=sr, extra=extra)
            length = int(.1 * sr / 2) * 2
            dark = 1 - math.exp(-2 * math.pi * 3500 / sr)
            smooth = math.exp(-1 / (.010 * sr))
            for ch in range(2):
                filtered = 0
                expected = []
                for n in range(count):
                    echo = 0
                    for shift in (0, length // 2):
                        start = ((n + shift) // length) * length - shift
                        age = n - start
                        index = start - 1 - age
                        if index >= 0:
                            echo += (1 - abs(2 * age / length - 1)) * off[ch][index]
                    filtered += dark * (echo - filtered)
                    expected.append(off[ch][n] + filtered * (1 - smooth ** (n + 1)))
                self.assertLess(max(abs(a-b) for a, b in zip(on[ch], expected)), 5e-6)
            self.assertEqual(on[0][:length//4], off[0][:length//4])
            self.assertNotEqual(on[0][-1000:], off[0][-1000:])
            self.assert_audio_equal(on, self.render(left, right, timeline, sr=sr, blocks=(1, 32, 511), inplace=False, extra=extra))
            dry = self.render(left, right, timeline, mix=0, sr=sr, repeats=1, duck=1)
            for actual, source in zip(dry, (left, right)):
                self.assertLess(max(abs(a-b) for a, b in zip(actual, source)), 1e-8)

    def test_trem_after_echo_pulses_tails_without_modulating_detectors_or_feedback(self):
        for sr in (44100, 48000):
            count = sr
            left = [.17 * math.sin(i * .071) if i < sr // 3 else 0 for i in range(count)]
            right = [-.09 * math.cos(i * .043) for i in range(count)]
            timeline = [(count, 2, 0, None, 0)]  # Free tremolo must work while stopped.
            settings = dict(sr=sr, repeats=.81, duck=.76)
            front = [(0, .57), (1, .63), (3, .5), (4, .62), (5, .78)]
            reference = self.render(left, right, timeline, extra=front, **settings)
            after = self.render(left, right, timeline, extra=front + [(7, .83), (12, 1)], **settings)
            # Independent per-sample cosine, applied OUTSIDE the complete echo
            # and duck/feedback path. Multiplying the captured history instead
            # would disagree, especially after the left-hand phrase has ended.
            coefficient = 1 - math.exp(-1 / (.002 * sr))
            gain = 1
            expected = [[], []]
            for n in range(count):
                target = 1 - .83 * (1 - math.cos(2 * math.pi * 2 * n / sr)) / 2
                gain += coefficient * (target - gain)
                for ch in range(2):
                    expected[ch].append(reference[ch][n] * gain)
            self.assert_audio_equal(after, expected, 5e-6)
            self.assertGreater(sum(v*v for v in reference[0][sr//2:]), 1e-7)
            before = self.render(left, right, timeline, extra=front + [(7, .83)], **settings)
            self.assertGreater(max(abs(a-b) for a, b in zip(after[0], before[0])), .001)
            self.assert_audio_equal(after, self.render(left, right, timeline,
                extra=front + [(7, .83), (12, 1)], blocks=(1, 32, 511), inplace=False, **settings))
            mixed = self.render(left, right, timeline, mix=.37,
                                extra=front + [(7, .83), (12, 1)], **settings)
            self.assert_audio_equal(mixed, [[x + .37 * (y-x) for x, y in zip(src, wet)]
                                           for src, wet in zip((left, right), expected)], 5e-6)

    def test_order_switch_fades_only_wet_clears_old_echoes_and_handles_retargeting(self):
        sr = 48000
        # DC exposes clicks independently of waveform slope. After a long
        # phrase, switch during silence: old captured tails must not reappear.
        # Continue beyond a complete ring wrap to catch stale-history leakage.
        timeline = [(24000, 2, 0, None, 0), (4000, 2, 0, None, 0),
                    (sr * 5, 2, 0, None, 0)]
        count = sum(t[0] for t in timeline)
        left = [.2] * 24000 + [0] * (count - 24000)
        right = [-.11] * 24000 + [0] * (count - 24000)
        switched = self.render(left, right, timeline, repeats=.8,
                               automation={1: [(12, 1)]})
        self.assertGreater(max(abs(v) for v in switched[0][24000:24200]), .001)
        self.assertLess(max(abs(v) for ch in switched for v in ch[25000:]), 1e-7)
        self.assert_audio_equal(switched, self.render(left, right, timeline, repeats=.8,
            blocks=(1, 173, 511), inplace=False, automation={1: [(12, 1)]}))

        timeline = [(12000, 2, 0, None, 0)] + [(173, 2, 0, None, 0)] * 17 + [(4000, 2, 0, None, 0)]
        count = sum(t[0] for t in timeline)
        automation = {i: [(12, i % 2)] for i in range(1, 19)}
        constant = [[.2] * count, [-.11] * count]
        mixed = self.render(*constant, timeline, mix=.37, automation=automation)
        for values in mixed:
            self.assertTrue(all(math.isfinite(v) for v in values))
            self.assertLess(max(abs(a-b) for a, b in zip(values[11999:-1], values[12000:])), .002)
        dry = self.render(*constant, timeline, mix=0, automation=automation)
        self.assert_audio_equal(dry, constant, 1e-8)

    def test_all_sync_durations_hold_missing_timing_and_ignore_position(self):
        count = 24000
        left = [.13 * math.sin(i * .031) for i in range(count)]
        right = [-.07 * math.cos(i * .073) for i in range(count)]
        beats = [2, 3, 4/3, 1, 1.5, 2/3, .5, .75, 1/3, .25, .375, 1/6]
        for index, beat in enumerate(beats, 12):
            # Every division at this BPM must equal the 450 ms free choice.
            bpm = 60 * beat / .45
            reference = self.render(left, right, [(count, 6, 0, None, 0)])
            synced = self.render(left, right, [(6000, index, bpm, TEMPO_VALID, math.nan),
                (6000, index, bpm, RUNNING, 91.37), (6000, index, 0, None, -2),
                (6000, index, math.nan, RUNNING, 0)], blocks=(32, 511), inplace=False)
            self.assert_audio_equal(synced, reference)
        # No initial tempo uses 450 ms. Valid tempo changes change duration;
        # then invalid BPM/absent flags must hold that new duration.
        self.assert_audio_equal(reference, self.render(left, right, [(count, 19, 0, None, 0)]))
        reference = self.render(left, right, [(8000, 6, 0, None, 0), (16000, 2, 0, None, 0)])
        changed = self.render(left, right, [(8000, 19, 100, RUNNING, .7),
            (8000, 19, 450, TEMPO_VALID, 0), (4000, 19, -1, RUNNING, 1),
            (4000, 19, 120, PLAYING, 2)])
        self.assert_audio_equal(changed, reference)
        # Duration clamps at both ends, including extremely slow/fast tempos.
        for bpm, choice in ((1, 11), (100000, 0)):
            self.assert_audio_equal(self.render(left, right, [(count, 19, bpm, RUNNING, 0)]),
                                    self.render(left, right, [(count, choice, 0, None, 0)]))

    def test_linked_input_duck_and_bounded_feedback_decay(self):
        sr, count = 48000, 48000 * 10
        # Right-hand phrase ends; unrelated LEFT guitar must duck RIGHT echoes.
        right = [.25 * math.sin(i * .05) if i < 12000 else 0 for i in range(count)]
        left = [.6 if 12000 <= i < 36000 else 0 for i in range(count)]
        timeline = [(count, 6, 120, RUNNING, 0)]
        off = self.render(left, right, timeline, repeats=1, duck=0)
        ducked = self.render(left, right, timeline, repeats=1, duck=1)
        energy = lambda values: sum(v*v for v in values)
        self.assertLess(energy(ducked[1][18000:30000]), .03 * energy(off[1][18000:30000]))
        # More than six release time constants after the left phrase stops.
        self.assertGreater(energy(ducked[1][96000:108000]), .9 * energy(off[1][96000:108000]))
        self.assertGreater(energy(off[1][48000:60000]), 1e-8)
        self.assertLess(energy(off[1][-12000:]), .01 * energy(off[1][48000:60000]))
        self.assertLess(max(abs(v) for ch in off for v in ch), 4)
        # Stereo polarity stays intact even through feedback and self-ducking.
        mirrored = self.render(right, [-v for v in right], timeline, repeats=1, duck=1)
        self.assertLess(max(abs(a+b) for a, b in zip(*mirrored)), 1e-7)
        # Fresh prepare/resume clears both history and feedback.
        silence = [0] * count
        self.assertEqual(self.render(silence, silence, timeline, repeats=1), [silence, silence])

    def test_duration_automation_crossfades_without_steps(self):
        # Fill the longest history with DC. Every old/new window pair must
        # sum to unity during rapid retargeting, including at the ring wrap.
        timeline = [(210000, 0, 120, RUNNING, 0)]
        timeline += [(173, (i * 7) % 12, 120, RUNNING, 0) for i in range(100)]
        count = sum(item[0] for item in timeline)
        source = [[.19] * count, [-.07] * count]
        on = self.render(*source, timeline, blocks=(32, 511))
        for ch, amplitude in enumerate((.19, -.07)):
            self.assertLess(max(abs(v - 2 * amplitude) for v in on[ch][210000:]), 1e-5)
        self.assert_audio_equal(on, self.render(*source, timeline, blocks=(1, 97), inplace=False))
        off = self.render(*source, timeline, automation={1: [(11, 0)]})
        baseline = self.render(*source, timeline, level=0)
        for ch in range(2):
            self.assertLess(max(abs(a-b) for a, b in zip(off[ch][209900:210100], off[ch][209901:210101])), .001)
            self.assertEqual(off[ch][-2000:], baseline[ch][-2000:])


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
