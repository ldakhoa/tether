import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from manifests import dependency, render
from workspace import PRODUCTS, REQUIRED, count_tests, fingerprint, verify


def logs(labels, hit=True, runner="disk cache hit"):
    return "\n".join(json.dumps({
        "targetLabel": label, "mnemonic": mnemonic, "cacheHit": hit, "exitCode": 0,
        "runner": runner,
    }, indent=2) for label, mnemonic in labels)


class CacheTests(unittest.TestCase):
    def test_counts_project_actions_only(self):
        tools = logs([("@@external//:swift_tool", "CppCompile")])
        project = logs(REQUIRED) + logs([("//:unrelated", "SwiftCompile")], hit=False)
        self.assertEqual(verify(tools + project, True), (len(REQUIRED), len(REQUIRED) + 1))

    def test_missing_native_wasm_or_swift_action_fails(self):
        for target in REQUIRED:
            with self.subTest(target=target), self.assertRaisesRegex(ValueError, "Missing required"):
                verify(logs(REQUIRED - {target}) + logs([target], hit=False), True)

    def test_empty_logs_cannot_prove_cache_reuse(self):
        with self.assertRaisesRegex(ValueError, "Missing required"):
            verify("", True)

    def test_unrelated_remote_cache_does_not_prove_disk_reuse(self):
        with self.assertRaisesRegex(ValueError, "Missing required"):
            verify(logs(REQUIRED, runner="remote cache hit"), True)

    def test_every_checked_product_affects_the_fingerprint(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            for product in PRODUCTS:
                path = root / product
                path.parent.mkdir(exist_ok=True, parents=True)
                path.write_bytes(b"initial")
            digest = fingerprint(root)
            for product in PRODUCTS:
                path = root / product
                path.write_bytes(b"edited")
                self.assertNotEqual(fingerprint(root), digest)
                path.write_bytes(b"initial")
            path.write_bytes(b"")
            with self.assertRaisesRegex(ValueError, "Empty product"):
                fingerprint(root)


class TestReportTests(unittest.TestCase):
    def test_empty_skipped_or_unselected_tests_do_not_count(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "Suite").mkdir()
            xml = root / "Suite" / "test.xml"
            with self.assertRaisesRegex(ValueError, "No test targets"):
                count_tests(root, [])
            for case in ["", "<testcase><skipped/></testcase>", '<testcase status="notrun"/>']:
                xml.write_text(f"<testsuite>{case}</testsuite>")
                with self.assertRaisesRegex(ValueError, "No executed"):
                    count_tests(root, ["//:Suite"])
            xml.write_text('<testsuite><testcase/><testcase status="run"/></testsuite>')
            self.assertEqual(count_tests(root, ["//:Suite"]), 2)


class ManifestTests(unittest.TestCase):
    def test_mac_dependency(self):
        dep = {"product": ["Thing", "Package", None, {"platformNames": ["macos"]}]}
        self.assertEqual(dependency(dep), "Thing")
        with self.assertRaisesRegex(ValueError, "Unsupported condition"):
            dependency({"byName": ["Thing", {"platformNames": ["ios"]}]})

    def test_new_binary_is_not_silently_omitted(self):
        with self.assertRaisesRegex(ValueError, "Unknown binary"):
            render([{"name": "Example", "products": [], "targets": [{"type": "binary", "name": "New"}]}])


if __name__ == "__main__":
    unittest.main()
