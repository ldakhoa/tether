"""Offline checks of the probe's boundaries. A live pass requires hosted.py or the Mac wrapper."""

import io
import socket
import tempfile
from contextlib import redirect_stdout
import struct
import subprocess
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import hosted
from hosted import temporary_guest
from probe import (
    Emulator, agent_pid, check_pulse, color, decode, dex_hash, geometry, packet,
    probe, pulse_events, tap, target, transport, verify_dex, wait_for_pulse, window_state,
)


class TargetTests(unittest.TestCase):
    name = "TetherTest-Flow-1a2b3c4d-ABC"
    env = dict(TETHER_ISOLATED_TEST_DEVICES="1", TETHER_SIM_HELD="1", TETHER_EMULATOR_AVD=name,
               TETHER_EMULATOR_PID="4321", TETHER_EMULATOR_CONSOLE_PORT="5600",
               TETHER_EMULATOR_SERIAL="emulator-5600")

    def test_mac_wrapper_and_hosted_runner_only(self):
        expected = ("emulator-5600", 4321)
        self.assertEqual(target(self.env, self.name, "darwin"), expected)
        hosted = dict(self.env, FLEET_RUNNER="github-hosted", RUNNER_ARCH="X64", GITHUB_ACTIONS="true")
        self.assertEqual(target(hosted, self.name, "linux"), expected)
        with self.assertRaises(RuntimeError):
            target(dict(hosted, FLEET_RUNNER="self-hosted"), self.name, "linux")
        with self.assertRaises(RuntimeError):
            target(self.env, self.name, "linux")

    def test_reject_unverified_guest_before_adb(self):
        for change in (dict(TETHER_SIM_HELD="0"), dict(TETHER_ISOLATED_TEST_DEVICES="0"),
                       dict(TETHER_EMULATOR_SERIAL="physical"), dict(TETHER_EMULATOR_SERIAL="emulator-5602"),
                       dict(TETHER_EMULATOR_AVD="TetherTest-Flow-12345678-abc"), dict(TETHER_EMULATOR_PID="0"),
                       dict(TETHER_EMULATOR_CONSOLE_PORT="5601", TETHER_EMULATOR_SERIAL="emulator-5601"),
                       dict(ADB_SERVER_SOCKET="tcp:example.org:5037")):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                target({**self.env, **change}, self.name, "darwin")
        with self.assertRaises(RuntimeError):
            target(dict(self.env, TETHER_EMULATOR_AVD="Pixel_5"), "Pixel_5", "darwin")

    def test_require_one_shell_pid_before_agent_shutdown_check(self):
        self.assertEqual(agent_pid(b"TETHER_PID=4219\r\nREADY\r\n"), 4219)
        for invalid in (b"", b"TETHER_PID=1", b"TETHER_PID=12; cat", b"TETHER_PID=22\nTETHER_PID=21"):
            with self.assertRaises(RuntimeError):
                agent_pid(invalid)

    def test_require_one_online_transport(self):
        row = "emulator-5600 device model:pixel transport_id:21\n"
        self.assertEqual(transport("other device transport_id:42\n" + row, "emulator-5600"), "21")
        for invalid in ("", row * 2, row.replace("device", "offline"), "emulator-5600 device"):
            with self.assertRaises(RuntimeError):
                transport(invalid, "emulator-5600")


class IdentityTests(unittest.TestCase):
    def test_refuse_wrong_or_modified_source(self):
        for answers in (["other"], ["expected", " M Main.java"], ["expected", "?? Extra.java"]):
            with patch("hosted.output", side_effect=answers), self.assertRaises(RuntimeError):
                hosted.agent_source(Path("checkout"), "expected")

    def test_candidate_builder_only_and_distinct_sources_and_dex(self):
        with tempfile.TemporaryDirectory() as directory:
            candidate = Path(directory)
            earlier = candidate / "earlier-agent"
            java = Path("src/dev/tether/agent/Main.java")
            for root, label in ((candidate, "current"), (earlier, "earlier")):
                (root / hosted.BUILDER.parent).mkdir(parents=True)
                (root / hosted.BUILDER).write_text(label)
                source = root / hosted.AGENT / java
                source.parent.mkdir(parents=True)
                source.write_text(label)

            def build(args, **kwargs):
                shell, script, option = args
                self.assertEqual((shell, script.read_text(), option), ("bash", "current", "--force"))
                module = script.parents[1] / hosted.AGENT
                (module / "build").mkdir(exist_ok=True)
                (module / "build/TetherAndroidAgent.dex").write_bytes((module / java).read_bytes())

            def trial(choice, tree="older"):
                env = dict(AGENT_UNDER_TEST=choice, GITHUB_SHA="new", EARLIER_AGENT_SHA="old")
                answers = ["new", "", "newer", "old", "", tree]
                with tempfile.TemporaryDirectory() as scratch, patch("hosted.Path.cwd", return_value=candidate), \
                        patch("hosted.output", side_effect=answers), patch("hosted.subprocess.run", build), \
                        redirect_stdout(io.StringIO()):
                    path, built, refused = hosted.trial_agent(Path(scratch), env)
                    self.assertEqual(dex_hash(path), built)
                    return path.read_text(), refused

            with self.assertRaisesRegex(RuntimeError, "unknown agent trial"):
                trial("unknown")
            self.assertEqual(trial("current"), ("current", None))
            current = candidate / hosted.AGENT / "build/TetherAndroidAgent.dex"
            self.assertEqual(trial("earlier"), ("earlier", dex_hash(current)))
            with self.assertRaisesRegex(RuntimeError, "source trees are identical"):
                trial("earlier", "newer")
            (earlier / hosted.AGENT / java).write_text("current")
            with self.assertRaisesRegex(RuntimeError, "DEX files are identical"):
                trial("earlier")

    def test_guest_digest_is_bound_to_one_path_and_refuses_the_control(self):
        agent, control, path = "a" * 64, "b" * 64, "/guest/test.dex"
        guest = Mock()
        receipt = f"{agent}  {path}"
        guest.run.return_value = receipt
        with redirect_stdout(io.StringIO()):
            verify_dex(guest, path, agent, control)
        guest.run.assert_called_once_with("shell", "sha256sum", path, timeout=10)
        with self.assertRaisesRegex(RuntimeError, "accepted the current"):
            verify_dex(guest, path, agent, agent)
        for invalid in ("", agent, receipt + ".other", receipt + "\n" + receipt, f"{control}  {path}"):
            guest.run.return_value = invalid
            with self.assertRaisesRegex(RuntimeError, "identity mismatch"):
                verify_dex(guest, path, agent, control)

    def test_mismatched_push_stops_before_launch_or_input(self):
        with tempfile.TemporaryDirectory() as folder, patch("probe.Emulator") as emulator:
            apk = Path(folder) / "Pulse.apk"
            dex = Path(folder) / "selected.dex"
            apk.touch()
            dex.write_bytes(b"selected")
            guest = emulator.return_value
            with self.assertRaisesRegex(RuntimeError, "changed after build"):
                probe("trial", apk, dex, built_hash="0" * 64)
            emulator.assert_not_called()
            guest.run.side_effect = ["", "Success", "", "", "wrong receipt"]
            with self.assertRaisesRegex(RuntimeError, "identity mismatch"):
                probe("trial", apk, dex)
            calls = guest.run.call_args_list
            self.assertEqual(len(calls), 5)
            self.assertEqual(calls[2].args[:2], ("push", str(dex)))
            self.assertEqual(calls[-1].args, ("shell", "sha256sum", calls[2].args[-1]))


class AgentTests(unittest.TestCase):
    def read(self, function, data):
        server, client = socket.socketpair()
        with server, client:
            server.sendall(data)
            server.shutdown(socket.SHUT_WR)
            return function(client, time.monotonic() + 1)

    def test_focus_requires_one_exact_pulse_activity_and_diagnostics_are_flags_only(self):
        current = "  mCurrentFocus=Window{123 u0 dev.tether.pulse/dev.tether.pulse.Pulse}"
        screen = "mScreenOnFully=true\nmShowingLockscreen=false\nDisplay: mDisplayId=0\n"
        state = window_state(screen + current)
        self.assertEqual(state, {"pulseFocused": True, "focusKnown": True, "screenOn": True, "keyguard": False})
        self.assertTrue(window_state(screen + current.replace("/dev.tether.pulse.", "/."))["pulseFocused"])
        mirror = "Display: mDisplayId=1\n"
        self.assertTrue(window_state(mirror + "mCurrentFocus=null\n" + screen + current)["pulseFocused"])
        self.assertTrue(window_state(screen + current + "\n" + mirror + "mCurrentFocus=null")["pulseFocused"])
        self.assertFalse(window_state(screen + "mCurrentFocus=null\n" + mirror + current)["pulseFocused"])
        self.assertFalse(window_state(current)["pulseFocused"])
        for bad in ["", "mCurrentFocus=null", current + "\n" + current, current.replace("Pulse}", "PulseOther}"),
                    current.replace("dev.tether.pulse/", "other.dev.tether.pulse/"),
                    current.replace("mCurrentFocus", "mLastFocus")]:
            self.assertFalse(window_state(screen + bad)["pulseFocused"])

    def test_failed_trial_reports_cleanup_and_preserves_the_original_failure(self):
        log = io.StringIO()
        with tempfile.TemporaryDirectory() as parent:
            with redirect_stdout(log), self.assertRaisesRegex(RuntimeError, "no frame"):
                with temporary_guest(parent) as guest:
                    (guest / "avd").mkdir()
                    (guest / "avd" / "config.ini").write_text("test")
                    raise RuntimeError("no frame")
            self.assertFalse(guest.exists())
        self.assertEqual(log.getvalue(), "Removed disposable AVD directory\n")

    def test_only_the_verified_forward_is_removed_and_read_back(self):
        guest = Mock(serial="emulator-5600", device=["adb"])
        original = "emulator-5600 tcp:12345 localabstract:probe"
        neighbor = "emulator-5602 tcp:12345 localabstract:other"
        for initial, final, error in ((neighbor, "", "changed"), (original, original, "survived"),
                                      (original, neighbor, None)):
            guest.reset_mock()
            guest.run.side_effect = ["", final]
            with patch("probe.output", return_value=initial), redirect_stdout(io.StringIO()):
                if error:
                    with self.assertRaisesRegex(RuntimeError, error):
                        Emulator.remove_forward(guest, 12345, "localabstract:probe")
                else:
                    Emulator.remove_forward(guest, 12345, "localabstract:probe")
            if initial == neighbor:
                guest.run.assert_not_called()
            else:
                self.assertEqual([call.args for call in guest.run.call_args_list], [
                    ("forward", "--remove", "tcp:12345"), ("forward", "--list")])

    def test_only_synthetic_events_from_a_single_pulse_process_are_counted(self):
        guest = Mock()
        guest.run.side_effect = ["123", "private\nclick\nframe\nclicking\nclick\n"]
        self.assertEqual(pulse_events(guest), ["click", "frame", "click"])
        self.assertIn("--pid=123", guest.run.call_args.args)
        for invalid in ("", "123 456", "0"):
            guest.run.side_effect = [invalid]
            with self.assertRaises(RuntimeError):
                pulse_events(guest)

    def test_requires_uninterrupted_focus_and_ready_instance_before_input(self):
        active = dict(pulseFocused=True, screenOn=True, keyguard=False)
        elapsed = [0]
        def sleep(step):
            elapsed[0] += step
        def state(_):
            return dict(active, keyguard=elapsed[0] == 1, screenOn=elapsed[0] != 1.5)
        def events(_):
            return ["create", "frame"] * (1 if elapsed[0] < 3 else 2)
        with patch("probe.foreground", state), patch("probe.pulse_events", events), redirect_stdout(io.StringIO()):
            self.assertEqual(wait_for_pulse(None, lambda: elapsed[0], sleep), ["create", "frame"] * 2)
        self.assertEqual(elapsed[0], 5)
        for trace in (["create"], ["create", "frame", "click"]):
            with patch("probe.foreground", return_value=active), patch("probe.pulse_events", return_value=trace):
                with self.assertRaises(RuntimeError):
                    wait_for_pulse(None, lambda: elapsed[0], sleep)

    def test_only_one_click_after_current_activity_is_ready(self):
        check_pulse(["create", "frame", "create", "animation"], before_tap=True)
        for invalid in ([], ["frame"], ["create", "frame", "create"], ["create", "frame", "click"]):
            with self.assertRaises(RuntimeError):
                check_pulse(invalid, before_tap=True)
        check_pulse(["create", "animation", "click"])
        check_pulse(["create", "frame", "create", "frame", "click"])
        check_pulse(["create", "frame", "click", "create"])
        check_pulse(["create", "frame", "click", "create", "animation"])
        check_pulse(["create", "create", "frame", "click"])
        for events in ([], ["create"], ["frame", "click"], ["create", "click"],
                       ["create", "frame", "frame", "click"], ["create", "frame", "create", "click"],
                       ["create", "frame", "click", "click"], ["create", "frame", "click", "create", "animation", "click"]):
            with self.subTest(events=events), self.assertRaises(RuntimeError):
                check_pulse(events)

    def test_geometry_and_logical_touch(self):
        def header(display):
            return struct.pack(">B7i", 1, 1080, 2340, 888, 1920, 420, 0, display)
        size = self.read(geometry, header(0))
        self.assertEqual(size, (1080, 2340, 888, 1920))
        with self.assertRaises(RuntimeError):
            self.read(geometry, header(1))
        self.assertEqual(list(struct.iter_unpack(">BiBiBfff", tap(*size[:2]))), [
            (1, 0, 1, 0, 0, 540, 1170, 1), (1, 0, 1, 0, 2, 540, 1170, 0),
        ])

    def test_packet_bounds_and_truncation(self):
        def header(kind, size):
            return struct.pack(">BqII", kind, 123456789, 2, size)
        self.assertEqual(self.read(packet, header(2, 3) + b"abc"), (2, b"abc"))
        for invalid in (header(1, 3), header(2, 0), header(2, 4 * 1024 * 1024 + 1), header(2, 8) + b"a"):
            with self.assertRaises(RuntimeError):
                self.read(packet, invalid)

    def test_color_rejects_mixed_center_and_truncation(self):
        image = bytearray(b"\xff\0\0" * 64)
        image[3 * 27] = 0
        self.assertEqual(color(image), "other")
        with self.assertRaises(RuntimeError):
            color(image[:-1])

    def test_ffmpeg_decodes_single_and_dependent_frames(self):
        frames = b"\x00\x00\xff" * 4096 + b"\xff\x00\x00" * 4096
        for count, expected in ((1, "blue"), (2, "red")):
            stream = subprocess.run([
                "ffmpeg", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "64x64",
                "-i", "pipe:0", "-threads", "1", "-c:v", "libx264", "-pix_fmt", "yuv420p",
                "-sc_threshold", "0", "-f", "h264", "pipe:1",
            ], input=frames[:count * 4096 * 3], capture_output=True, check=True, timeout=5)
            self.assertEqual(decode(stream.stdout, time.monotonic() + 5), (count, expected))


if __name__ == "__main__":
    unittest.main()
