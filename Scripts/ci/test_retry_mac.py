"""Replay runner acquisition failures without contacting GitHub or sleeping."""

import unittest
from unittest.mock import patch

import retry_mac as ci


class RetryMac(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=10, path=".github/workflows/swift.yml", event="pull_request", head_branch="topic",
                        run_attempt=1, status="completed", conclusion="failure",
                        pull_requests=[dict(number=7)], head_sha="abc")
        self.job = dict(id=20, name="macOS checks", labels=["xcode-27"], run_attempt=1,
                        status="completed", conclusion="cancelled", runner_id=0, steps=[],
                        check_run_url="https://example.com/check-runs/30")
        self.jobs = [self.job, dict(conclusion="success"), dict(conclusion="skipped")]
        self.error = dict(annotation_level="failure", path=".github", message=ci.ACQUISITION_ERROR)
        self.pr = dict(state="open", head=dict(sha="abc"))
        self.posts = []
        self.responses = {
            "actions/runs/10": self.run,
            "actions/runs/10/attempts/1/jobs?per_page=100": dict(total_count=3, jobs=self.jobs),
            "check-runs/30/annotations": [self.error],
            "pulls/7": self.pr,
            "git/ref/heads/main": dict(object=dict(sha="abc")),
            "actions/workflows/swift.yml/runs?event=pull_request&head_sha=abc&per_page=1":
                dict(workflow_runs=[self.run]),
        }
        api = patch.object(ci, "api", side_effect=self.request)
        api.start()
        self.addCleanup(api.stop)
        delay = patch.object(ci.time, "sleep")
        self.sleep = delay.start()
        self.addCleanup(delay.stop)

    def request(self, path, method="GET"):
        if method == "POST":
            self.posts.append(path)
        else:
            return self.responses[path]

    def test_retries_with_backoff_then_stops(self):
        for attempt, delay in ci.DELAYS.items():
            self.run["run_attempt"] = self.job["run_attempt"] = attempt
            self.responses[f"actions/runs/10/attempts/{attempt}/jobs?per_page=100"] = dict(
                total_count=3, jobs=self.jobs)
            self.assertTrue(ci.retry(10, attempt))
            self.sleep.assert_called_with(delay)
        self.assertFalse(ci.retry(10, len(ci.DELAYS) + 1))
        self.assertEqual(self.posts, ["actions/runs/10/rerun-failed-jobs"] * len(ci.DELAYS))

    def test_several_macs_without_a_machine_are_retried_together(self):
        self.jobs[1] = dict(self.job, id=21, check_run_url="https://example.com/check-runs/31")
        self.responses["check-runs/31/annotations"] = [self.error]
        self.assertTrue(ci.retry(10, 1))
        self.assertEqual(self.posts, ["actions/runs/10/rerun-failed-jobs"])
        self.responses["check-runs/31/annotations"] = []
        self.assertFalse(ci.retry(10, 1))

    def test_a_push_is_retried_while_it_is_the_head_of_main(self):
        self.run.update(event="push", head_branch="main", pull_requests=[], path=".github/workflows/core.yml")
        self.job["labels"] = ["macos-26"]
        self.responses["actions/workflows/core.yml/runs?event=push&head_sha=abc&per_page=1"] = dict(
            workflow_runs=[self.run])
        self.assertTrue(ci.retry(10, 1))
        self.responses["git/ref/heads/main"] = dict(object=dict(sha="def"))
        self.assertFalse(ci.retry(10, 1))
        self.assertEqual(len(self.posts), 1)

    def test_never_retries_other_failures_or_manual_cancellations(self):
        for record, changes in (
            (self.run, dict(event="workflow_dispatch", path="other.yml", conclusion="cancelled",
                            status="in_progress", run_attempt=2, pull_requests=[])),
            (self.job, dict(labels=["ubuntu-latest"], runner_id=42,
                            steps=[dict(name="Checkout")], run_attempt=2, conclusion="failure")),
            (self.error, dict(annotation_level="notice", path="tests", message="Cancelled")),
            (self.jobs[1], dict(conclusion="failure")),
        ):
            for field, value in changes.items():
                with self.subTest(field=field, value=value), patch.dict(record, {field: value}):
                    self.assertFalse(ci.retry(10, 1))
        self.responses["check-runs/30/annotations"] = []
        self.assertFalse(ci.retry(10, 1))
        self.sleep.assert_not_called()
        self.assertEqual(self.posts, [])

    def test_rechecks_after_backoff(self):
        for record, changes in ((self.pr, dict(state="closed")), (self.pr["head"], dict(sha="def")),
                                (self.run, dict(id=11, run_attempt=2, status="queued"))):
            for field, value in changes.items():
                with self.subTest(field=field), patch.dict(record):
                    self.sleep.side_effect = lambda seconds: record.update({field: value})
                    self.assertFalse(ci.retry(10, 1))
        self.assertEqual(self.posts, [])


if __name__ == "__main__":
    unittest.main()
