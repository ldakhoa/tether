import json
import subprocess
import unittest
from unittest.mock import Mock

from flow_simulator import boot, retire


class RetirementTests(unittest.TestCase):
    name = "TetherTest-Flow-1234ABCD-345"
    identifier = "12345678-1234-1234-1234-123456789ABC"

    def listing(self, *names):
        rows = [{"udid": self.identifier, "name": name} for name in names]
        rows.append({"udid": "other", "name": self.name})
        return json.dumps({"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-26-3": rows}})

    def test_invalid_arguments_never_inspect_or_delete(self):
        for name, identifier in [("iPhone", self.identifier), (self.name, "all"), (self.name, "unavailable")]:
            run = Mock()
            with self.assertRaises(ValueError):
                retire(name, identifier, run)
            run.assert_not_called()

    def test_unverified_identity_never_deletes(self):
        for result in [self.listing(), self.listing("other"), self.listing(self.name, self.name),
                       '{"devices":{}}', "invalid"]:
            run = Mock(return_value=result)
            with self.assertRaises(ValueError):
                retire(self.name, self.identifier, run)
            run.assert_called_once_with("list", "devices", "-j")

    def test_boot_checks_the_disposable_target_first(self):
        for result in [self.listing(), self.listing("other"), self.listing(self.name, self.name)]:
            launch = Mock()
            with self.assertRaises(ValueError):
                boot(self.name, self.identifier, Mock(return_value=result), launch)
            launch.assert_not_called()

    def test_boot_has_one_deadline_and_never_replays(self):
        for failure in (None, subprocess.TimeoutExpired("bootstatus", 360),
                        subprocess.CalledProcessError(1, "bootstatus")):
            run = Mock(return_value=self.listing(self.name))
            launch = Mock(side_effect=failure)
            if failure:
                with self.assertRaises(type(failure)):
                    boot(self.name, self.identifier, run, launch)
            else:
                boot(self.name, self.identifier, run, launch)
            run.assert_called_once_with("list", "devices", "-j")
            launch.assert_called_once_with(
                ["/usr/bin/xcrun", "simctl", "bootstatus", self.identifier, "-b"],
                timeout=360, check=True, stdout=subprocess.DEVNULL)

    def test_recheck_but_never_replay_deletion(self):
        found = self.listing(self.name)
        for replies, failure in [
            ([found, None, found, self.listing()], None),
            ([found, None] + [found] * 6, ValueError),
            ([found, None, '{"devices":{}}'], ValueError),
            ([found, None, '{"devices":{"other":[]}}'], ValueError),
            ([found, subprocess.TimeoutExpired("delete", 30)], subprocess.TimeoutExpired),
        ]:
            run = Mock(side_effect=replies)
            if failure:
                with self.assertRaises(failure):
                    retire(self.name, self.identifier, run, Mock())
            else:
                retire(self.name, self.identifier, run, Mock())
            self.assertEqual([call.args for call in run.call_args_list if call.args[0] == "delete"],
                             [("delete", self.identifier)])


if __name__ == "__main__":
    unittest.main()
