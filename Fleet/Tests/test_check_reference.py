"""Negative checks for the frozen provider comparison. No network or upstream execution."""
import re
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from check_reference import AGENT_FILES, FLEET, verify_agents


class AgentReferenceTests(unittest.TestCase):
    def setUp(self):
        self.text = (FLEET / "AGENT-OPERATIONS.md").read_text(encoding="utf-8")
        self.evidence = set(re.findall(r"^- E(\d+)\b", (FLEET / "READINESS.md").read_text(encoding="utf-8"), re.M))
        verify_agents(self.text, self.evidence)

    def test_unknown_missing_and_duplicate_operations(self):
        row, = [line for line in self.text.splitlines() if line.startswith("| `reach`")]
        for replacement in ("", row + "\n" + row, row.replace("`reach`", "`other`")):
            with self.subTest(replacement=replacement[:28]), self.assertRaises(ValueError):
                verify_agents(self.text.replace(row, replacement), self.evidence)

    def test_platform_status_and_proof(self):
        row, = [line for line in self.text.splitlines() if line.startswith("| `launch-env`")]
        cells = row[2:-2].split(" | ")
        for index, replacement in enumerate(("`unknown`", "No", "Yes", "", "Done", "E9999999")):
            change = cells.copy()
            change[index] = replacement
            with self.subTest(index=index), self.assertRaises(ValueError):
                verify_agents(self.text.replace(row, "| " + " | ".join(change) + " |"), self.evidence)

    def test_moved_or_changed_source(self):
        path = next(iter(AGENT_FILES))
        with self.assertRaisesRegex(ValueError, "Missing pin"):
            verify_agents(self.text.replace(path, "future.ts"), self.evidence)
        with TemporaryDirectory() as directory:
            file = Path(directory) / path
            file.parent.mkdir(parents=True)
            file.write_text("changed", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "Check pinned source"):
                verify_agents(self.text, self.evidence, Path(directory))
