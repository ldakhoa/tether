"""Run a workflow's Mac jobs again when all that failed is that GitHub assigned them no Mac."""

import json
import os
import subprocess
import sys
import time


ACQUISITION_ERROR = "The job was not acquired by Runner of type hosted even after multiple attempts"
DELAYS = {1: 60, 2: 120, 3: 240, 4: 240}
WORKFLOWS = (".github/workflows/swift.yml", ".github/workflows/core.yml")
MACS = (["xcode-27"], ["macos-26"])


def api(path, method="GET"):
    endpoint = f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"
    result = subprocess.check_output(["gh", "api", "--method", method, endpoint])
    if method == "GET":
        return json.loads(result)


def never_started(job, attempt):
    """GitHub gave this Mac job no machine. A person's cancellation of a queued job looks the same,
    apart from the annotation."""
    if not (job.get("labels") in MACS and job["run_attempt"] == attempt and job["status"] == "completed"
            and job["conclusion"] == "cancelled" and job.get("runner_id") == 0
            and job.get("steps") == []):
        return False
    check_id = int(job["check_run_url"].rsplit("/", 1)[1])
    annotations = api(f"check-runs/{check_id}/annotations")
    return any(item["annotation_level"] == "failure" and item["path"] == ".github"
               and item["message"] == ACQUISITION_ERROR for item in annotations)


def only_unassigned_macs(run_id, attempt):
    page = api(f"actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100")
    jobs = page["jobs"]
    failures = [job for job in jobs if job["conclusion"] not in ("success", "skipped")]
    return (len(jobs) == page["total_count"] and bool(failures)
            and all(never_started(job, attempt) for job in failures))


def is_current(run):
    """Whether the run still checks the head of its open pull request, or of main."""
    if run["event"] == "push":
        return run["head_branch"] == "main" and api("git/ref/heads/main")["object"]["sha"] == run["head_sha"]
    if len(run["pull_requests"]) != 1:
        return False
    pr = api(f"pulls/{run['pull_requests'][0]['number']}")
    return pr["state"] == "open" and pr["head"]["sha"] == run["head_sha"]


def failed_attempt(run, run_id, attempt):
    return (run["id"] == run_id and run["run_attempt"] == attempt
            and run["status"] == "completed" and run["conclusion"] == "failure")


def retry(run_id, attempt):
    if attempt not in DELAYS:
        return False
    run = api(f"actions/runs/{run_id}")
    if not (failed_attempt(run, run_id, attempt) and run["path"] in WORKFLOWS
            and run["event"] in ("pull_request", "push")):
        return False
    if not is_current(run) or not only_unassigned_macs(run_id, attempt):
        return False

    print(f"GitHub assigned no Mac. Waiting {DELAYS[attempt]} seconds.", flush=True)
    time.sleep(DELAYS[attempt])
    # Another push, a manual rerun or a duplicate completion event can race the delay.
    if not is_current(run) or not failed_attempt(api(f"actions/runs/{run_id}"), run_id, attempt):
        return False
    workflow = run["path"].rsplit("/", 1)[1]
    latest = api(f"actions/workflows/{workflow}/runs?event={run['event']}&head_sha={run['head_sha']}&per_page=1")
    if [item["id"] for item in latest["workflow_runs"]] != [run_id]:
        return False

    api(f"actions/runs/{run_id}/rerun-failed-jobs", method="POST")
    print(f"Requested retry {attempt} of run {run_id}.")
    return True


if __name__ == "__main__":
    if not retry(int(sys.argv[1]), int(sys.argv[2])):
        print("Nothing to retry.")
