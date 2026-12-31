"""Give an app to others as a page that takes edits while they have it open.

The first run writes a folder for a static host: Tether's page, the page with the runtime
(runtime.py) and the parts of the app (engine.py). Each later run with the same folder compiles what
changed since, and brings the folder up to date. An open page gets the edit in one of two ways:

- a page published as a Claude Artifact reads it from the Artifact's database. The run says which
  documents to write there, and keeps them in a folder beside the first one. It has them all again
  the next time, until it is told that they were sent;
- a page on any other host reads `edits.json` again every few seconds.

hosted.js is the other half.
"""

import base64
import gzip
import hashlib
import json
from pathlib import Path
import pickle
import secrets
import shutil
import sys

import build
from hot.engine import CompileError, Engine

# What one document and one call may hold, with room for what is around the data.
DOCUMENT, CALL, FILES = 240 << 10, 900 << 10, 50


def documents(state, engine, folder):
    """Write the parts that neither the published page nor its database has, and what the app is made of
    now. Returns the calls that put them in the database, in this order."""
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    state["printed"] = {}
    calls, size = [[]], 0

    def add(path, content):
        nonlocal size
        file = folder / (path.replace("/", "-") + ".json")
        text = json.dumps(content, separators=(",", ":"))
        file.write_text(text)
        if size + len(text) > CALL or len(calls[-1]) == FILES:
            calls.append([])
            size = 0
        calls[-1].append(dict(op="set", path=path, file_path=str(file)))
        size += len(text)

    for part in engine.parts():
        if part.number in state["sent"]:
            continue
        code = packed(part)
        pieces = [code[at:at + DOCUMENT] for at in range(0, len(code), DOCUMENT)]
        for index, data in enumerate(pieces):
            add(f"parts/{state['share']}-{part.number}-{index}", {"data": data})
        state["printed"][part.number] = len(pieces)
    add(f"edits/{state['share']}-{state['version']}", edits(state, engine))
    return calls


def packed(part):
    return base64.b64encode(gzip.compress(part.data, 9, mtime=0)).decode()


def edits(state, engine):
    """What the app is made of. `pieces` counts a part's documents; one without them is in the folder."""
    return dict(share=state["share"], version=state["version"], status="ready", message="", starts=engine.starts,
                parts=[dict(path=f"/parts/{part.number}", kind=part.kind, forget=part.forget,
                            pieces=(state["sent"] | state["printed"]).get(part.number, 0)) for part in engine.parts()])


def write_folder(state, engine, folder):
    """The folder has every part of the current app, for a page that is opened or published now."""
    parts = folder / "parts"
    parts.mkdir(exist_ok=True)
    names = {f"{part.number}.txt": part for part in engine.parts()}
    for old in parts.iterdir():
        if old.name not in names:
            old.unlink()
    for name, part in names.items():
        if not (parts / name).exists():
            (parts / name).write_text(packed(part))
    answer = edits(state, engine)
    for part in answer["parts"]:
        part["pieces"] = 0
    (folder / "edits.json").write_text(json.dumps(answer))


def keep(path, state, engine):
    """Whole or not at all, so that a run that is stopped does not end the folder's life."""
    engine.pause()
    path.with_suffix(".new").write_bytes(pickle.dumps((state, engine)))
    path.with_suffix(".new").replace(path)


def share(source, folder, name, device, tether, sent=False):
    """`sent` says that the calls of the run before are in the database."""
    source = source.resolve(strict=True)
    key = hashlib.sha256(f"{source}\n{folder}".encode()).hexdigest()[:16]
    kept = build.cache_folder() / "hot/shares" / key
    try:
        state, engine = pickle.loads((kept / "state").read_bytes()) if folder.exists() else (None, None)
    except (OSError, pickle.PickleError, AttributeError, EOFError):
        raise ValueError(f"{folder} was not written from {source} on this computer. Choose a new folder.") from None
    try:
        if engine is None:
            shutil.rmtree(kept, ignore_errors=True)
            kept.mkdir(parents=True)
            engine = Engine(source, name, kept)
            viewer, notices = engine.start()
            # Which parts are in the published folder (0) or in this many documents, and up to which
            # version the page can know everything.
            state = dict(share=secrets.token_hex(6), version=1, delivered=1, runtime=engine.runtime.key,
                         sent={part.number: 0 for part in engine.parts()}, printed={})
            build.export(viewer, notices, folder, engine.name, device, tether, {"follows": True, "share": state["share"]})
            print(folder)
        else:
            if sent:
                state["sent"].update(state["printed"])
                state.update(printed={}, delivered=state["version"])
            before = [part.number for part in engine.parts()], engine.starts
            engine.resume()
            if engine.runtime.key != state["runtime"]:
                raise ValueError(f"This version of Tether Preview cannot add to {folder}. Choose a new folder.")
            why = engine.update()
            if ([part.number for part in engine.parts()], engine.starts) == before:
                print("Nothing changed.", file=sys.stderr)
            else:
                state["version"] += 1
                if why:
                    print(f"The app opens again with this edit, because {why}.", file=sys.stderr)
    except CompileError as error:
        raise ValueError(str(error)) from None
    calls = documents(state, engine, Path(f"{folder}-edit")) if state["delivered"] < state["version"] else []
    keep(kept / "state", state, engine)
    # Not before: the next run would give the same numbers to other parts.
    write_folder(state, engine, folder)
    if calls:
        print(json.dumps(calls, indent=1))
