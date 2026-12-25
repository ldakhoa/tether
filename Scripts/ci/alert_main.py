"""Tell the configured Claude threads that a workflow failed on main.

MAIN_CI_ALERT_HOOKS holds one receiver per line: the address of a scheduled task's API trigger, a
space and that trigger's token.
"""

import json
import os
import sys
import time
import urllib.error
import urllib.request

import retry_mac


HOST = "https://api.anthropic.com/"
EVENTS = ("push", "schedule", "workflow_dispatch")
BUSY = (429, 503)
DELAYS = (10, 60)
TIME_LIMIT = "exceeded the maximum execution time"


def timed_out(job):
    """GitHub also calls a job cancelled when it runs into its time limit."""
    if job["conclusion"] != "cancelled" or not job.get("runner_id"):
        return False
    check_id = int(job["check_run_url"].rsplit("/", 1)[1])
    return any(TIME_LIMIT in (item["message"] or "")
               for item in retry_mac.api(f"check-runs/{check_id}/annotations"))


def broken_jobs(run):
    """The jobs that found a fault. A job that a newer merge replaced, or that GitHub gave no Mac,
    is cancelled and says nothing about main."""
    path = f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100"
    return [job for job in retry_mac.api(path)["jobs"]
            if job["conclusion"] in ("failure", "timed_out") or timed_out(job)]


def alert(run):
    """The message about a run, or None when main is not known to be broken."""
    if run["head_branch"] != "main" or run["event"] not in EVENTS or run["status"] != "completed":
        return None
    jobs = broken_jobs(run)
    if not jobs and run["conclusion"] != "startup_failure":
        return None
    pulls = retry_mac.api(f"commits/{run['head_sha']}/pulls")
    lines = [f"CI failed on main: {run['name']}, attempt {run['run_attempt']}",
             f"Commit: {run['head_sha']}"]
    lines += [f"Pull request: {pull['html_url']}" for pull in pulls]
    lines.append(f"Run: {run['html_url']}")
    lines += [f"Failed job: {job['name']} {job['html_url']}" for job in jobs]
    if not jobs:
        lines.append("The workflow could not start.")
    return "\n".join(lines)


def receivers(value):
    found = [tuple(line.split()) for line in value.splitlines() if line.strip()]
    if any(len(item) != 2 or not item[0].startswith(HOST) for item in found):
        # The lines hold tokens, so say what is wrong without showing them.
        raise ValueError(f"Each line of MAIN_CI_ALERT_HOOKS needs an address on {HOST} and a token.")
    return found


def post(address, token, text):
    """Deliver one message. Only an answer that says nothing was started is tried again."""
    request = urllib.request.Request(address, json.dumps({"text": text}).encode(), {
        "Authorization": f"Bearer {token}",
        "Content-Type": "application/json",
        "anthropic-version": "2023-06-01",
    })
    for delay in (*DELAYS, None):
        try:
            with urllib.request.urlopen(request, timeout=30):
                return None
        except urllib.error.HTTPError as error:
            if error.code not in BUSY or delay is None:
                return f"HTTP {error.code}"
        except OSError as error:
            return type(error).__name__
        time.sleep(delay)


def deliver(text, hooks):
    """Send to every receiver, also when one of them fails."""
    delivered = True
    for number, (address, token) in enumerate(hooks, 1):
        problem = post(address, token, text)
        print(f"Receiver {number}: {problem or 'told'}")
        delivered = delivered and problem is None
    return delivered


def main(run_id):
    text = alert(retry_mac.api(f"actions/runs/{run_id}"))
    if text is None:
        print("Nothing to report.")
        return True
    print(text)
    hooks = receivers(os.environ.get("MAIN_CI_ALERT_HOOKS", ""))
    if not hooks:
        print("::warning::MAIN_CI_ALERT_HOOKS is not set, so nobody was told.")
    return deliver(text, hooks)


if __name__ == "__main__":
    sys.exit(0 if main(int(sys.argv[1])) else 1)
