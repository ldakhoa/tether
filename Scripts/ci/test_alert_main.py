"""Replay finished runs of main without contacting GitHub or a receiver."""

import io
import unittest
import urllib.error
from unittest.mock import patch

import alert_main as ci


HOOKS = f"{ci.HOST}one/fire token-one\n\n{ci.HOST}two/fire token-two\n"


class AlertMain(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=10, name="Swift", event="push", head_branch="main", head_sha="abc",
                        run_attempt=2, status="completed", conclusion="failure",
                        html_url="https://example.com/runs/10")
        self.jobs = [self.job("macOS app", "success"), self.job("Swift packages", "failure")]
        self.annotations = []
        for target, name, replacement in (
                (ci.retry_mac, "api", self.request), (ci.time, "sleep", lambda delay: None),
                (ci.urllib.request, "urlopen", self.open), (ci, "print", lambda *text: None)):
            patcher = patch.object(target, name, replacement, create=name == "print")
            patcher.start()
            self.addCleanup(patcher.stop)
        self.sent = []
        self.answers = {}

    def job(self, name, conclusion, runner_id=5):
        return dict(name=name, conclusion=conclusion, runner_id=runner_id,
                    html_url="https://example.com/jobs/20",
                    check_run_url="https://example.com/check-runs/30")

    def request(self, path):
        return {
            "actions/runs/10": self.run,
            "actions/runs/10/attempts/2/jobs?per_page=100": dict(jobs=self.jobs),
            "check-runs/30/annotations": self.annotations,
            "commits/abc/pulls": [dict(html_url="https://example.com/pull/7")],
        }[path]

    def open(self, request, timeout):
        self.sent.append(request)
        codes = self.answers.get(request.full_url)
        if codes:
            raise urllib.error.HTTPError(request.full_url, codes.pop(0), "", {}, None)
        return io.BytesIO()

    def test_names_the_commit_its_pull_request_and_only_the_failed_jobs(self):
        self.assertEqual(ci.alert(self.run), "\n".join((
            "CI failed on main: Swift, attempt 2", "Commit: abc",
            "Pull request: https://example.com/pull/7", "Run: https://example.com/runs/10",
            "Failed job: Swift packages https://example.com/jobs/20")))

    def test_a_job_that_got_no_mac_or_was_replaced_is_not_a_fault(self):
        self.jobs[1] = self.job("Swift packages", "cancelled", runner_id=0)
        self.assertIsNone(ci.alert(self.run))
        self.run["conclusion"] = "cancelled"
        self.jobs[1] = self.job("Swift packages", "cancelled")
        self.annotations = [dict(message="The operation was canceled.")]
        self.assertIsNone(ci.alert(self.run))

    def test_a_failure_in_a_cancelled_run_and_a_time_limit_are_faults(self):
        self.run["conclusion"] = "cancelled"
        self.assertIn("Swift packages", ci.alert(self.run))
        self.jobs[1] = self.job("Swift packages", "cancelled")
        self.annotations = [dict(message=f"The job has {ci.TIME_LIMIT} of 30m0s")]
        self.assertIn("Swift packages", ci.alert(self.run))

    def test_a_workflow_that_could_not_start_is_a_fault(self):
        self.run["conclusion"] = "startup_failure"
        self.jobs = []
        self.assertIn("could not start", ci.alert(self.run))

    def test_a_pull_request_is_never_reported(self):
        self.run["head_branch"] = "topic"
        self.assertIsNone(ci.alert(self.run))
        # A fork may name its branch main.
        self.run.update(head_branch="main", event="pull_request")
        self.assertIsNone(ci.alert(self.run))

    def test_tells_every_receiver_with_its_own_token(self):
        with patch.dict(ci.os.environ, MAIN_CI_ALERT_HOOKS=HOOKS):
            self.assertTrue(ci.main(10))
        self.assertEqual([(item.full_url, item.get_header("Authorization")) for item in self.sent],
                         [(f"{ci.HOST}one/fire", "Bearer token-one"),
                          (f"{ci.HOST}two/fire", "Bearer token-two")])

    def test_a_refusal_fails_the_job_but_not_the_other_receivers(self):
        self.answers[f"{ci.HOST}one/fire"] = [401]
        with patch.dict(ci.os.environ, MAIN_CI_ALERT_HOOKS=HOOKS):
            self.assertFalse(ci.main(10))
        self.assertEqual(len(self.sent), 2)

    def test_a_busy_receiver_is_tried_again(self):
        self.answers[f"{ci.HOST}one/fire"] = [503, 429]
        self.assertTrue(ci.deliver("text", ci.receivers(HOOKS)[:1]))
        self.assertEqual(len(self.sent), 3)

    def test_a_token_is_sent_nowhere_else_and_not_shown(self):
        for line in ("https://example.com/fire token-one", "token-one"):
            with self.assertRaises(ValueError) as caught:
                ci.receivers(line)
            self.assertNotIn("token-one", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
