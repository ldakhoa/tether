import io
import re
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

from check_fleet_slots import CLIPBOARD, EMULATOR, IDENTITY, LEASES, LINK, REQUIRED, SIMULATOR, SLOTS, check


class SlotEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.root = ET.Element("testsuite")
        for suite, names in REQUIRED.items():
            for name in names:
                ET.SubElement(self.root, "testcase", classname=suite, name=name)
        self.live = self.root.find("testcase[@name='provisionsAndRetiresInAPrivateSet()']")

    def report(self):
        return io.BytesIO(ET.tostring(self.root))

    def test_required_cases_still_exist_in_the_test_targets(self):
        # Fail before booting a simulator when a filtered test was renamed or removed.
        # Only the actual xUnit reports can prove that it ran once and passed.
        packages = Path(__file__).resolve().parents[2] / "Packages"
        functions = {}
        for group in (SIMULATOR, SLOTS, EMULATOR, IDENTITY, LINK, LEASES):
            for suite, names in group.items():
                target = suite.split(".")[0]
                if target not in functions:
                    sources = packages / target.removesuffix("Tests") / "Tests" / target
                    functions[target] = {
                        name
                        for path in sources.rglob("*.swift")
                        for name in re.findall(r"\bfunc\s+(\w+)\s*\(", path.read_text(encoding="utf-8"))
                    }
                for case in names:
                    with self.subTest(suite=suite, case=case):
                        self.assertTrue(case.split("(")[0] in functions[target], f"Missing {suite}.{case}")

    def test_complete_with_unrelated_skipped_suite(self):
        ET.SubElement(ET.SubElement(self.root, "testcase", classname="Android"), "skipped")
        check([io.BytesIO(b"<testsuite/>"), self.report()])

    def test_separate_steps_require_their_own_evidence(self):
        for required, other in (
            (SLOTS, CLIPBOARD), (CLIPBOARD, SLOTS), (IDENTITY, LEASES),
            (LEASES, IDENTITY), (LINK, LEASES), (LEASES, LINK),
        ):
            self.root.clear()
            for suite, names in required.items():
                for name in names:
                    ET.SubElement(self.root, "testcase", classname=suite, name=name)
            check([self.report()], required)
            with self.assertRaises(ValueError):
                check([self.report()], other)
            with self.assertRaises(ValueError):
                check([self.report()])

    def test_incomplete_live_test(self):
        for status in ("skipped", "failure", "error"):
            with self.subTest(status=status):
                marker = ET.SubElement(self.live, status)
                with self.assertRaises(ValueError):
                    check([self.report()])
                self.live.remove(marker)

    def test_wrong_suite_with_same_name_and_count(self):
        self.live.set("classname", "Other")
        with self.assertRaises(ValueError):
            check([self.report()])

    def test_missing_clipboard_or_stopped_monitor(self):
        for suite in ("TetherSimulatorTests.SimulatorClipboardTests", "TetherDaemonTests.DaemonShutdownTests"):
            with self.subTest(suite=suite):
                case = self.root.find(f"testcase[@classname='{suite}']")
                marker = ET.SubElement(case, "skipped")
                with self.assertRaises(ValueError):
                    check([self.report()])
                case.remove(marker)

    def test_lease_reports_cannot_be_substituted_or_skipped(self):
        with self.assertRaises(ValueError):
            check([self.report()], LEASES)
        self.root.clear()
        for suite, names in LEASES.items():
            for name in names:
                ET.SubElement(self.root, "testcase", classname=suite, name=name)
        check([self.report()], LEASES)
        with self.assertRaises(ValueError):
            check([self.report()])
        late = self.root.find("testcase[@name='delayedTimerCannotReviveAnExpiredWorker()']")
        ET.SubElement(late, "skipped")
        with self.assertRaises(ValueError):
            check([self.report()], LEASES)

    def test_clipboard_alone_cannot_cover_simulator_deadlines(self):
        with self.assertRaises(ValueError):
            check([self.report()], SIMULATOR)
        for suite, names in SIMULATOR.items():
            if suite not in CLIPBOARD:
                for name in names:
                    ET.SubElement(self.root, "testcase", classname=suite, name=name)
        check([self.report()], SIMULATOR)
        ET.SubElement(self.root.find("testcase[@name='expiredBudgetNeverStartsACommand()']"), "skipped")
        with self.assertRaises(ValueError):
            check([self.report()], SIMULATOR)

    def test_emulator_requires_both_enabled_cases(self):
        with self.assertRaises(ValueError):
            check([self.report()], EMULATOR)
        for suite, names in EMULATOR.items():
            for name in names:
                ET.SubElement(self.root, "testcase", classname=suite, name=name)
        check([self.report()], EMULATOR)
        ET.SubElement(self.root.find("testcase[@name='unconfirmedRetirementBlocksReplenishment()']"), "skipped")
        with self.assertRaises(ValueError):
            check([self.report()], EMULATOR)

    def test_missing_pool_case(self):
        self.root.remove(self.root.find("testcase[@name='concurrentReservationsAndStaleRelease()']"))
        with self.assertRaises(ValueError):
            check([self.report()])

    def test_duplicate_reports_and_missing_results(self):
        with self.assertRaises(ValueError):
            check([self.report(), self.report()])
        with self.assertRaises(ValueError):
            check([])


if __name__ == "__main__":
    unittest.main()
