"""Offline checks of the probe's boundaries. A live pass requires hosted.py or the Mac wrapper."""

import socket
import struct
import subprocess
import time
import unittest

from probe import agent_pid, color, decode, geometry, packet, tap, target, transport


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


class AgentTests(unittest.TestCase):
    def read(self, function, data):
        server, client = socket.socketpair()
        with server, client:
            server.sendall(data)
            server.shutdown(socket.SHUT_WR)
            return function(client, time.monotonic() + 1)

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
