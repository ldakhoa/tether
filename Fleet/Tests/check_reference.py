"""Check the frozen Fleet comparison index, without fetching or executing upstream code."""
import argparse
import collections
import hashlib
import re
from pathlib import Path

FLEET = Path(__file__).resolve().parents[1]
PIN = "6995cc7a31d84f8fe309b9af5795ea4504fed495"
TAG = "027f66887b9f4731db86c36f056692ee7b2537ff"
REPO = "https://github.com/jo-duchan/tapflow/"
BLOB = REPO + "blob/" + PIN + "/"
# English and Korean product docs plus the four root files below.
CONTENT = "3fba6acc62f3d3f65451516cf6eb33796ad0e8818ce56eca29b8c028d2c18a68"
INDEX = "142730c400b252238e8e3c8f62c573eb29666487a473e7a673162e5b310535e2"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def verify_tree(root, cases, docs, operations, issues):
    files = ["CHANGELOG.md", "README.md", "ROADMAP.md", "VISION.md"]
    pages = [p.relative_to(root).as_posix() for p in (root / "docs").rglob("*.md")
             if p.name not in {"AGENTS.md", "CLAUDE.md"}]
    digest = hashlib.sha256()
    for path in sorted(files + pages):
        digest.update(path.encode() + b"\0" + hashlib.sha256((root / path).read_bytes()).digest())
    require(digest.hexdigest() == CONTENT, "Reference document contents differ from " + PIN)
    require(set(docs) == {p for p in pages if not p.startswith("docs/ko/")}, "Documentation paths differ")
    for path, count in docs.items():
        lines = (root / path).read_text(encoding="utf-8").splitlines()
        require(sum(line.startswith("## ") for line in lines) == count, f"Check sections in {path}")
    for page in ("api", "cli"):
        path = f"docs/reference/{page}.md"
        lines = (root / path).read_text(encoding="utf-8").splitlines()
        headings = {i: m[1] for i, line in enumerate(lines, 1) if (m := re.match(r"^#{2,3} \x60([^\x60]+)\x60", line))}
        require(operations[page] == headings, f"Missing or changed heading in {path}")
    changes = {}
    for n, line in enumerate((root / "CHANGELOG.md").read_text(encoding="utf-8").splitlines(), 1):
        if line.startswith("## ["):
            tag = line[4:].split("]")[0]
        if line.startswith("- "):
            changes[n] = "After tag" if tag == "Unreleased" else tag
    require(cases["CHANGELOG"] == changes, "Changelog entries or versions differ")
    roadmap = (root / "ROADMAP.md").read_text(encoding="utf-8")
    for number in re.findall(r"tapflow/issues/(\d+)", roadmap):
        require(number in issues, f"Missing ROADMAP issue {number}")
    planned = roadmap.split("## Not planned")[0]
    for n, line in enumerate(planned.splitlines(), 1):
        if line.lstrip().startswith("- ") or 38 <= n <= 57:
            require(n in cases["ROADMAP"], f"Missing ROADMAP line {n}")


def verify(fleet, root=None):
    readiness, behaviors, sources = [(fleet / (name + ".md")).read_text(encoding="utf-8")
                                    for name in ("READINESS", "BEHAVIORS", "SOURCES")]
    evidence = re.findall(r"^- E(\d+)\b", readiness, re.M)
    require(len(evidence) >= 386 and list(map(int, evidence)) == list(range(1, len(evidence) + 1)),
            "Check evidence IDs for omissions, duplicates or reordering")
    require(REPO + "tree/" + TAG in sources and REPO + "tree/" + PIN in sources, "Missing release or tree")
    gates = set(re.findall(r"^\| ([A-Z0-9]+) · [^|]+\| [^|]+ \| [^|]+ \| [^|]+ \|$", readiness, re.M))
    cases = {"ROADMAP": {}, "CHANGELOG": {}}
    statuses = collections.Counter()
    index = []
    gate = None
    for line in behaviors.splitlines():
        if line.startswith("## "):
            gate = line.split(" · ")[-1]
            require(gate in gates, f"No implementation gate for {gate}")
        if not line.startswith("| ["):
            continue
        link, check, result = line[2:-2].split(" | ")
        m = re.fullmatch(r"\[(.+) L(\d+)\]\(" + re.escape(BLOB) + r"(ROADMAP|CHANGELOG)\.md#L(\d+)\)", link)
        require(m and m[2] == m[4] and check.strip() and gate, f"Check source and acceptance for {link}")
        label, number, source, _ = m.groups()
        cases[source][int(number)] = label
        index.append(link)
        status = result.split(" · ")[0]
        require(status in {"Open", "Partial", "Local", "Hosted", "Blocked", "Verified"}, f"Unknown status for {link}")
        refs = re.findall(r"\bE(\d+)\b", result)
        require((status == "Open" or refs) and all(ref in evidence for ref in refs), f"Check evidence for {link}")
        statuses[status] += 1
    require(len(cases["ROADMAP"]) == 83 and len(cases["CHANGELOG"]) == 547 and len(index) == 630,
            "Expected 83 roadmap and 547 changelog cases")
    docs = {}
    operations = {"api": {}, "cli": {}}
    issues = set()
    for line in sources.splitlines():
        if not line.startswith("| ["):
            continue
        link, *cells = line[2:-2].split(" | ")
        url = link.split("](")[1].split(")")[0]
        index.append(url)
        if url.startswith(BLOB + "docs/"):
            require(cells[0] in gates, f"Unknown gate for {link}")
            path, _, anchor = url.removeprefix(BLOB).partition("#L")
            if anchor:
                operations[Path(path).stem][int(anchor)] = link.split("](")[0][2:-1]
            else:
                docs[path] = int(cells[1])
        else:
            require(url.startswith((REPO + "issues/", REPO + "pull/")), f"Unexpected source {url}")
            issues.add(url.rsplit("/", 1)[1])
            gate = cells[0].split(" · ")[0] if " · " in link else cells[-1]
            require(gate in gates, f"Unknown issue gate for {link}")
    # Sort so moving a row to a better implementation section is harmless.
    digest = hashlib.sha256("\n".join(sorted(index)).encode()).hexdigest()
    require(digest == INDEX, f"Frozen source keys changed ({digest})")
    if root:
        verify_tree(root, cases, docs, operations, issues)
    print(f"Fleet E{evidence[-1]} · 630 comparison rows {dict(statuses)}")
    print(f"{len(docs)} English pages, {sum(docs.values())} sections, "
          f"{len(operations['api'])} API operations, {len(operations['cli'])} CLI commands, "
          f"{len(issues)} issue and PR references")
    print("Checked source bytes and index." if root else "Checked index only.")
    print("No runtime results inferred.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tree", nargs="?", type=Path, help="Optional local checkout of " + PIN)
    verify(FLEET, parser.parse_args().tree)
