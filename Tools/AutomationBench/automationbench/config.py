"""Load the app manifest and the workload data, and pick what applies to an app."""

import copy
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent


def load(apps_path=None, workloads_path=None):
    apps = json.loads(Path(apps_path or HERE / "apps.json").read_text())
    workloads = json.loads(Path(workloads_path or HERE / "workloads.json").read_text())
    return apps, workloads


def app_defaults(apps, workloads, app):
    """The names `$home_controls` and friends stand for, with the app's own overrides."""
    defaults = copy.deepcopy(workloads.get("defaults", {}))
    defaults["controls"] = list(apps.get("controls", {}))
    defaults["names"] = ["Alpha", "Bravo", "Charlie", "Delta", "Echo"]
    defaults.update(app.get("defaults", {}))
    return defaults


def selectors_for(apps, app):
    from .verify import Selectors
    labels = {control: info["label"] for control, info in apps.get("controls", {}).items() if "label" in info}
    return Selectors(labels, app.get("selectors", {}), app.get("identifier_prefix", ""))


def applicable(workloads, app, only=None, group=None):
    """Workloads whose requirements the app meets, and the ones it does not (with the reason)."""
    chosen, skipped = [], []
    for workload in workloads["workloads"]:
        if only and workload["id"] not in only:
            continue
        if group and workload["group"] != group:
            continue
        missing = [r for r in workload.get("requires", []) if r not in app.get("capabilities", [])]
        if missing:
            skipped.append((workload["id"], f"needs {', '.join(missing)}"))
        else:
            chosen.append(workload)
    return chosen, skipped
