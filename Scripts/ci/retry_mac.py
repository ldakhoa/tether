"""Retry the Swift PR job only when GitHub could not assign a hosted Mac."""

import json
import os
import subprocess
import sys
import time


ACQUISITION_ERROR = "The job was not acquired by Runner of type hosted even after multiple attempts"
DELAYS = {1: 60, 2: 120}


def api(path, method="GET"):
    endpoint = f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"
    result = subprocess.check_output(["gh", "api", "--method", method, endpoint])
    if method == "GET":
        return json.loads(result)


def unassigned_mac(run_id, attempt):
    page = api(f"actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100")
    jobs = page["jobs"]
    failures = [job for job in jobs if job["conclusion"] not in ("success", "skipped")]
    if len(jobs) != page["total_count"] or len(failures) != 1:
        return None
    job = failures[0]
    if not (job["name"] == "macOS checks" and job["labels"] == ["xcode-27"]
            and job["run_attempt"] == attempt and job["status"] == "completed"
            and job["conclusion"] == "cancelled" and job.get("runner_id") == 0
            and job.get("steps") == []):
        return None

    # A queued job cancelled by a person can also have no runner and no steps.
    check_id = int(job["check_run_url"].rsplit("/", 1)[1])
    annotations = api(f"check-runs/{check_id}/annotations")
    if any(item["annotation_level"] == "failure" and item["path"] == ".github"
           and item["message"] == ACQUISITION_ERROR for item in annotations):
        return job["id"]
    return None


def failed_attempt(run, run_id, attempt):
    return (run["id"] == run_id and run["run_attempt"] == attempt
            and run["status"] == "completed" and run["conclusion"] == "failure")


def retry(run_id, attempt):
    if attempt not in DELAYS:
        return False
    run = api(f"actions/runs/{run_id}")
    if not (failed_attempt(run, run_id, attempt) and run["path"] == ".github/workflows/swift.yml"
            and run["event"] == "pull_request" and len(run["pull_requests"]) == 1):
        return False
    job_id = unassigned_mac(run_id, attempt)
    if job_id is None:
        return False

    print(f"Mac job {job_id} received no runner. Waiting {DELAYS[attempt]} seconds.", flush=True)
    time.sleep(DELAYS[attempt])
    # Another push, a manual rerun or a duplicate completion event can race the delay.
    number = run["pull_requests"][0]["number"]
    pr = api(f"pulls/{number}")
    sha = run["head_sha"]
    if pr["state"] != "open" or pr["head"]["sha"] != sha:
        return False
    latest = api(f"actions/workflows/swift.yml/runs?event=pull_request&head_sha={sha}&per_page=1")
    runs = latest["workflow_runs"]
    if not runs or not failed_attempt(runs[0], run_id, attempt):
        return False

    api(f"actions/jobs/{job_id}/rerun", method="POST")
    print(f"Requested retry {attempt} for Mac job {job_id}.")
    return True


if __name__ == "__main__":
    if not retry(int(sys.argv[1]), int(sys.argv[2])):
        print("No eligible Mac job to retry.")
