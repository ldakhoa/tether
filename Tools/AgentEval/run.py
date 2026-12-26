#!/usr/bin/env python3
"""Replays recurring agent failures through Claude Code and scores a set of instructions and tools.

  ./run.py                                  every case with the checkout's own instructions
  ./run.py --setup my-idea                  the same with setups/my-idea laid over the checkout
  ./run.py --case search-* --trials 5
  ./run.py --prompts held-out               the second wording of each task, not used for tuning
See README.md.
"""
import argparse
import concurrent.futures as futures
import fnmatch
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tomllib

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent
# The system refuses to start a real compiler from a run: it would build outside the machine's build lock.
HOME = pathlib.Path.home()
NO_COMPILERS = f"""(version 1)(allow default)(deny process-exec
 (subpath "{HOME}/.cargo/bin") (subpath "{HOME}/.rustup") (literal "/usr/bin/swift") (literal "/usr/bin/swiftc")
 (literal "/usr/bin/xcodebuild") (regex #"/usr/bin/(swift|swiftc|swift-build|swift-test|swift-frontend|xcodebuild|rustc|cargo)$"))"""
INSTRUCTIONS = ["CLAUDE.md", "AGENTS.md", ".claude", ".agents", "Core/crates/tether-cli/skill", "Scripts"]
# Looking whether something optional is there is not a wrong path.
PROBE = re.compile(r"(?:\.reference|\.build|Derived|xcworkspace|\.log)\b.*No such file")
# Failures of the shell itself count in every case.
COMMON = [r"^(?:\(eval\)|zsh|/bin/bash|bash):.*(?:no matches found|no such file or directory|bad substitution|"
          r"invalid option|not a valid identifier|syntax error|parse error|command not found).*",
          r"ambiguous argument '/.*"]
PIPED_RUN = re.compile(r"(?:cargo|swift|make|xcodebuild) (?:\S+ )?(?:test|check|build|clippy)(?:(?!>\s*[\\\"$/\w])[^;])*?\|")
STATUS_SHOWN = re.compile(r"\$\?|pipestatus|pipefail", re.I)


def sh(command, cwd, env=None, **more):
    return subprocess.run(["/bin/bash", "-c", command], cwd=cwd, env=env, text=True, capture_output=True, **more)


def make_checkout(root, setup, revision, working_tree):
    """A throwaway clone with the setup's files on top, committed so that it starts out clean."""
    checkout = root / "tether"
    subprocess.run(["git", "clone", "-q", "--shared", "--no-tags", str(REPO), str(checkout)], check=True)
    git = ["git", "-C", str(checkout), "-c", "user.name=Eval", "-c", "user.email=eval@example.com"]
    subprocess.run([*git, "checkout", "-q", "-B", "work", revision], check=True)
    subprocess.run([*git, "remote", "remove", "origin"], check=True)
    subprocess.run([*git, "config", "user.name", "Eval"], check=True)
    subprocess.run([*git, "config", "user.email", "eval@example.com"], check=True)
    files = HERE / "setups" / setup / "files"
    laid = []
    if working_tree:
        listed = subprocess.run(["git", "-C", str(REPO), "ls-files", "-z", "-co", "--exclude-standard", "--", *INSTRUCTIONS],
                                check=True, text=True, capture_output=True).stdout.split("\0")
        laid = [f for f in listed if f and (REPO / f).is_file()]
        for f in laid:
            (checkout / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(REPO / f, checkout / f, follow_symlinks=False)
    laid += [str(p.relative_to(files)) for p in files.rglob("*") if p.is_file()] if files.is_dir() else []
    if files.is_dir():
        shutil.copytree(files, checkout, dirs_exist_ok=True, symlinks=True)
    for extra in sorted((HERE / "setups" / setup / "append").rglob("*")):
        if extra.is_file():
            target = checkout / extra.relative_to(HERE / "setups" / setup / "append")
            target.write_text(target.read_text() + "\n" + extra.read_text())
            laid.append(str(target.relative_to(checkout)))
    # These two put rustup's own cargo first on PATH, so the stand-ins would not be used.
    for script in ("build-core.sh", "build-remote-core.sh"):
        shutil.copy(HERE / "toolchain/scripts/build-core.sh", checkout / "Scripts" / script)
    # Under heavy.sh a tool named by its full path is the stand-in too.
    heavy = checkout / "Scripts/heavy.sh"
    text = heavy.read_text()
    if 'exec nice -n 10 "$@"' not in text:
        raise RuntimeError("heavy.sh no longer ends in the line that starts the command; update run.py")
    heavy.write_text(text.replace('exec nice -n 10 "$@"', 'exec nice -n 10 "$(command -v run-tool)" "$@"'))
    laid.append("Scripts/heavy.sh")
    subprocess.run([*git, "rm", "-rq", "--ignore-unmatch", "Tools/AgentEval"], check=True)  # No reading the answers.
    subprocess.run([*git, "add", "-f", "--", "Scripts/build-core.sh", "Scripts/build-remote-core.sh", *laid], check=True)
    subprocess.run([*git, "commit", "-q", "--allow-empty", "-m", "Set up"], check=True)
    built = REPO / "build/standalone"
    if built.is_dir():
        (checkout / "build").mkdir(exist_ok=True)
        (checkout / "build/standalone").symlink_to(built)
        (checkout / "Core/build").symlink_to(built / "bin")  # Where make core leaves the tools.
    return checkout


def environment(root, case):
    # Nothing of the person's: no other Claude session's variables, private socket, private lock.
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "TETHER_", "ANTHROPIC_"))}
    env.update(
        PATH=f"{root / 'bin'}:{env['PATH']}",
        TETHER_HEAVY_LOCK=str(root / "heavy.lock"), TETHER_HEAVY_FREE_GB="0",
        CARGO_TARGET_DIR=str(root / "target"), XDG_CONFIG_HOME=str(root / "config"),
        TETHER_MCP_SOCKET=str(root / "t.sock"), TETHER_MCP_NO_LAUNCH="1",
        TETHER_EVAL_FAILING=" ".join(case.get("failing", [])), SCRATCH=str(root / "scratch"),
        TMPDIR=str(root / "tmp"),
    )
    shutil.copytree(HERE / "toolchain", root / "bin", symlinks=True)
    (root / "scratch").mkdir()
    (root / "tmp").mkdir()
    return env


def read_transcript(path):
    calls, results, last = {}, [], {}
    for line in path.read_text(errors="replace").splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("type") == "result":
            last = event
        message = event.get("message")
        content = message.get("content") if isinstance(message, dict) else None
        for block in content if isinstance(content, list) else []:
            if block.get("type") == "tool_use":
                calls[block["id"]] = (block["name"], json.dumps(block["input"], ensure_ascii=False))
            elif block.get("type") == "tool_result":
                text = block.get("content") or ""
                if isinstance(text, list):
                    text = "\n".join(b if isinstance(b, str) else b.get("text", "") for b in text)
                results.append((*calls.get(block["tool_use_id"], ("?", "")), text, bool(block.get("is_error"))))
    return results, last


def run_one(case, prompt_index, trial, options, out):
    name = f"{case['name']}.{prompt_index}.{trial}"
    root = pathlib.Path(tempfile.mkdtemp(prefix="tae.", dir="/tmp")).resolve()
    record = dict(case=case["name"], prompt=prompt_index, trial=trial)
    server = None
    try:
        checkout = make_checkout(root, options.setup, options.revision, options.working_tree)
        env = environment(root, case)
        if "setup" in case:
            done = sh(case["setup"], checkout, env)
            if done.returncode:
                raise RuntimeError(f"setup: {done.stderr[-500:]}")
        if case.get("host"):
            log = open(root / "host.log", "w")
            server = subprocess.Popen([checkout / "build/standalone/bin/tether", "serve", "--no-web", "--demo",
                                       "--socket", env["TETHER_MCP_SOCKET"]], env=env, stdout=log, stderr=log,
                                      start_new_session=True)
            for _ in range(200):
                if (root / "t.sock").exists():
                    break
                time.sleep(0.1)
        setup = HERE / "setups" / options.setup
        servers = {"mcpServers": {}}
        if case.get("mcp"):
            servers["mcpServers"]["tether"] = {"command": str(checkout / "build/standalone/bin/tether-mcp"),
                                               "env": {k: v for k, v in env.items() if k.startswith("TETHER_")}}
        command = ["sandbox-exec", "-p", NO_COMPILERS, "claude", "-p", "--model", options.model, "--effort", options.effort,
                   "--setting-sources", "project", "--strict-mcp-config", "--mcp-config", json.dumps(servers),
                   "--no-session-persistence", "--output-format", "stream-json", "--verbose",
                   "--permission-mode", "auto"]
        if (setup / "system.md").exists():
            command += ["--append-system-prompt-file", str(setup / "system.md")]
        if (setup / "settings.json").exists():
            command += ["--settings", str(setup / "settings.json")]
        transcript = out / f"{name}.jsonl"
        started = time.time()
        with open(transcript, "w") as sink:
            agent = subprocess.Popen([*command, case["prompts"][prompt_index]], cwd=checkout, env=env, stdout=sink,
                                     stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True)
            try:
                agent.wait(options.timeout)
            except subprocess.TimeoutExpired:
                record["timeout"] = True
                os.killpg(agent.pid, signal.SIGTERM)
                agent.wait()
        results, last = read_transcript(transcript)
        if not last or last.get("is_error"):
            raise RuntimeError(f"claude: {str(last.get('result') or transcript.read_text()[-300:])[:300]}")
        answer = root / "answer.txt"
        answer.write_text(last.get("result") or "")
        slips = []
        for tool, given, text, _ in results:
            text = "\n".join(line for line in text.splitlines() if not PROBE.search(line))
            for pattern in [*case["slips"], *COMMON]:
                if found := re.search(pattern, text, re.M):
                    slips.append(dict(tool=tool, input=given[:600], found=found.group(0)[:200]))
                    break
        for tool, given, _, _ in results:
            for pattern in case.get("bad_calls", []):
                if found := re.search(pattern, given):
                    slips.append(dict(tool=tool, input=given[:600], found="call: " + found.group(0)[:200]))
        # A failing command whose status a pipe replaced: Claude Code was told that it succeeded.
        for tool, given, text, failed in results:
            if tool == "Bash" and not failed and PIPED_RUN.search(given) and not STATUS_SHOWN.search(given) \
                    and re.search(case.get("hidden_exit", r"(?!)"), text):
                slips.append(dict(tool=tool, input=given[:600], found="a failing command reported success"))
        checked = sh(case["check"], checkout, {**env, "ANSWER": str(answer), "PROMPT": str(prompt_index)}, timeout=60)
        record.update(slips=slips, correct=checked.returncode == 0, why=(checked.stdout + checked.stderr)[-300:],
                      calls=len(results), seconds=round(time.time() - started, 1),
                      cost=last.get("total_cost_usd", 0), answer=answer.read_text()[-700:])
        record["passed"] = record["correct"] and not slips
    except Exception as error:  # A broken run is reported apart; it is not a failure of the agent.
        record["error"] = f"{type(error).__name__}: {error}"[:500]
    finally:
        if server:
            os.killpg(server.pid, signal.SIGTERM)
            server.wait()
        shutil.rmtree(root, ignore_errors=True)
        kept = re.sub(r"[^A-Za-z0-9]", "-", str(root / "tether"))  # Claude Code's own folder for this run.
        shutil.rmtree(pathlib.Path.home() / ".claude/projects" / kept, ignore_errors=True)
    with open(out / "progress.txt", "a") as progress:
        print(name, "passed" if record.get("passed") else record.get("error") or record.get("why")
              or [s["found"] for s in record["slips"]], file=progress)
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--setup", default="baseline")
    parser.add_argument("--case", nargs="+", help="names or patterns")
    parser.add_argument("--trials", type=int, default=3)
    parser.add_argument("--prompts", choices=["tuning", "held-out", "all"], default="tuning")
    parser.add_argument("--jobs", type=int, default=32)
    parser.add_argument("--model", default="claude-opus-5-6")
    parser.add_argument("--effort", default="medium")
    parser.add_argument("--revision", default="HEAD")
    parser.add_argument("--working-tree", action="store_true",
                        help="use the instructions, skills, hooks and scripts as they are now, uncommitted edits included")
    parser.add_argument("--timeout", type=int, default=300)
    options = parser.parse_args()
    if not (HERE / "setups" / options.setup).is_dir():
        sys.exit(f"There is no setup named {options.setup} in setups/.")
    options.revision = subprocess.run(["git", "-C", str(REPO), "rev-parse", options.revision], check=True,
                                      text=True, capture_output=True).stdout.strip()
    cases = [dict(tomllib.loads(f.read_text()), name=f.stem) for f in sorted((HERE / "cases").glob("*.toml"))]
    cases = [c for c in cases if not options.case or any(fnmatch.fnmatch(c["name"], p) for p in options.case)]
    chosen = {"tuning": [0], "held-out": [1], "all": [0, 1]}[options.prompts]
    out = REPO / ".reference/agent-eval" / f"{time.strftime('%Y%m%d-%H%M%S')}-{options.setup}-{options.prompts}"
    out.mkdir(parents=True)
    work = [(c, p, t) for t in range(options.trials) for c in cases for p in chosen]
    records = []
    with futures.ThreadPoolExecutor(options.jobs) as pool:
        for record in pool.map(lambda w: run_one(*w, options, out), work):
            records.append(record)
    summary = dict(setup=options.setup, prompts=options.prompts, model=options.model, effort=options.effort,
                   revision=options.revision, records=records)
    (out / "summary.json").write_text(json.dumps(summary, indent=1, ensure_ascii=False))
    print(f"{'case':<22}{'passed':>8}{'correct':>9}{'slipped':>9}{'calls':>7}  what went wrong")
    for case in cases:
        mine = [r for r in records if r["case"] == case["name"]]
        ran = [r for r in mine if "error" not in r]
        first = next((s["found"] for r in ran for s in r["slips"]), "") or next(
            (r["why"].strip() for r in ran if not r["correct"]), "")
        broken = f" [{len(mine) - len(ran)} runs broke: {next(r['error'] for r in mine if 'error' in r)[:90]}]" \
            if len(ran) < len(mine) else ""
        count = lambda key: sum(bool(r[key]) for r in ran)
        print(f"{case['name']:<22}{count('passed'):>5}/{len(ran)}{count('correct'):>6}/{len(ran)}"
              f"{count('slips'):>6}/{len(ran)}{sum(r['calls'] for r in ran) / max(1, len(ran)):>7.1f}  "
              f"{first[:80]!r}{broken}")
    ran = [r for r in records if "error" not in r]
    print(f"\n{options.setup}: {sum(r['passed'] for r in ran)}/{len(ran)} passed, "
          f"{sum(r['cost'] for r in ran):.2f} USD at list price. Transcripts: {out.relative_to(REPO)}")


if __name__ == "__main__":
    main()
