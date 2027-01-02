"""Decide how an edit reaches a running SwiftUI app.

`patch` compares the source the app runs with the source now. When only the bodies of functions
and computed properties changed, or something was added that nothing else depends on, it returns
Swift files that replace just those. Anything else raises `Whole`: the app has to be compiled again
as one module.
"""

from dataclasses import dataclass, field
from difflib import SequenceMatcher
import json
import os
import re
import subprocess

TYPES = {"struct_decl", "class_decl", "enum_decl", "actor_decl", "extension_decl", "protocol"}
STRING = re.compile(rb'(#*)("""|")')
TOKEN = re.compile(rb'''
    0x[\da-f_]+ (\.[\da-f_]+)? (p[+-]?[\d_]+)? | 0[bo][\d_]+ | \d[\d_]* (\.\d[\d_]*)? (e[+-]?[\d_]+)?
    | (?P<hashes>\#+)/ (\\.|[^\\])*? /(?P=hashes) | / (\\.|[^\\/\n])+ /   # a regular expression
    | `[^`]+` | \#?[\w$\x80-\xff]+                                        # a name
    | ((?!//|/\*)[-/=+!*%<>&|^~?.])+                                      # an operator
    | .''', re.S | re.X | re.I)
# A new member of a type with other conformances could be what satisfies one of them. In a type that
# has only these, it has one of the names below, which the compiler otherwise fills in itself.
PLAIN = {"View", "Identifiable", "Hashable", "Equatable", "Sendable"}
FILLED_IN = {"==", "hash", "hashValue", "id"}
# Tells the runtime where each view is written (HotCode.swift). Every module gets one of its own, which
# the compiler takes before SwiftUI's.
EXPRESSIONS = """
extension SwiftUI.ViewBuilder {
    @usableFromInline nonisolated static func buildExpression<V: SwiftUI.View>(
        _ view: V, file: StaticString = #fileID, function: StaticString = #function, line: Int = #line, column: Int = #column
    ) -> V {
        _tetherHotExpression(view, file, function, line, column)
        return view
    }
}
"""
# What Xcode turns on for an app that is run from it.
LANGUAGE = ["-swift-version", "5", "-enable-bare-slash-regex", "-D", "DEBUG"]


class Whole(Exception):
    """The edit is more than a change to bodies."""


@dataclass
class Declaration:
    kind: str  # body (its implementation can be replaced), stored, type, import or other
    key: str
    text: str
    name: str = ""
    path: str = ""  # of a type
    head: str = ""
    node: str = ""
    main: bool = False
    constant: bool = False
    static: bool = False
    generic: bool = False
    line: int = field(default=0, compare=False)
    start: int = field(default=0, compare=False)  # the line that `text` starts in
    owner: "Declaration" = field(default=None, compare=False, repr=False)
    members: list = field(default_factory=list)


def squeeze(text):
    return re.sub(r"\s+", " ", re.sub(r"(?<!:)//.*", "", text)).strip()


def code(text):
    """The text without what never changes the program: comments, indentation and empty lines.

    Leaves a line as it is when a string or a regular expression may be in it, or around it. At worst
    an edited comment then counts as an edit.
    """
    if '"""' in text or "#/" in text:
        return text
    lines = []
    for line in text.splitlines():
        line = re.sub(r'^([^"/]*)//.*', r"\1", line).strip()
        if line:
            lines.append(line if re.search(r'["/]', line) else re.sub(r"\s+", " ", line))
    return "\n".join(lines)


def token_end(data, at):
    """Where the token that starts at `at` ends."""
    opened = STRING.match(data, at)
    if not opened:
        return TOKEN.match(data, at).end()
    at, close, escape = opened.end(), opened[2] + opened[1], b"\\" + opened[1]
    while not data.startswith(close, at):
        if data.startswith(escape + b"(", at):
            # What it inserts is code, which can have strings of its own.
            at, depth = at + len(escape) + 1, 1
            while depth:
                depth += {b"(": 1, b")": -1}.get(data[at:at + 1], 0)
                at = token_end(data, at)
        else:
            at += len(escape) + 1 if data.startswith(escape, at) else 1
    return at + len(close)


def name_of(node):
    name = node.get("name")
    return name.get("base_name", {}).get("name", "") if isinstance(name, dict) else ""


def parse(path, target):
    """The declarations in one file."""
    library = [] if path.name == "main.swift" else ["-parse-as-library"]
    result = subprocess.run(["swiftc", "-frontend", "-dump-parse", "-dump-ast-format", "json", "-target",
                             target, *LANGUAGE, *library, str(path)], capture_output=True)
    if result.returncode:
        raise SyntaxError(result.stderr.decode(errors="replace"))
    return declarations(path.read_bytes(), json.loads(result.stdout).get("items", []), None)


def declarations(data, nodes, owner):
    result, at = [], 0
    prefix = owner.path + "." if owner else ""

    def cut(node, attributes):
        start = min([node["range"]["start"]] + [a["range"]["start"] for a in attributes if a.get("range")])
        if data[start - 1:start] == b"@":
            start -= 1
        # A range ends where its last token starts.
        return data[start:token_end(data, node["range"]["end"])].decode(), data.count(b"\n", 0, start) + 1

    while at < len(nodes):
        node = nodes[at]
        at += 1
        kind = node["_kind"]
        if not node.get("range") or kind in ("var_decl", "enum_element_decl"):
            continue
        if kind == "pattern_binding_decl":
            variables = []
            while (at < len(nodes) and nodes[at]["_kind"] == "var_decl"
                   and nodes[at]["range"]["start"] <= node["range"]["end"]):
                variables.append(nodes[at])
                at += 1
            text, start = cut(node, [a for v in variables for a in v.get("attrs", [])])
            names = [name_of(v) for v in variables]
            accessors = [a for v in variables for a in v.get("accessors", [])]
            computed = len(names) == 1 and any(a.get("get") for a in accessors)
            result.append(Declaration(
                "body" if computed else "stored", prefix + ",".join(names), text, names[0] if names else "",
                head=squeeze(text.split("{")[0]), node=kind, start=start, owner=owner,
                constant=any(v.get("let") for v in variables), static=any(v.get("static") for v in variables)))
            continue
        text, start = cut(node, node.get("attrs", []))
        head = squeeze(text.split("{")[0])
        line = data.count(b"\n", 0, node["range"]["start"]) + 1
        if kind == "import_decl":
            result.append(Declaration("import", head, text))
        elif kind == "func_decl":
            result.append(Declaration("body", prefix + head, text, name_of(node), head=head, node=kind, start=start, owner=owner))
        elif kind in TYPES:
            name = name_of(node)
            if kind == "extension_decl":
                name = path = re.search(r"\bextension\s+([\w.]+(?=$|\s*:|\s+where\b)|.+)", head)[1]
            else:
                path = prefix + name
            made = Declaration("type", head if kind == "extension_decl" else path, text, name, path, head, kind,
                               any(a["_kind"] == "main_type_attr" for a in node.get("attrs", [])),
                               # `[Item]` and `Item?` are generic too.
                               generic=bool(node.get("generic_params") or owner and owner.generic
                                            or not re.fullmatch(r"[\w.]+", path)),
                               line=line, start=start, owner=owner)
            made.members = declarations(data, node.get("members", []), made)
            result.append(made)
        else:
            key = prefix + kind + " " + head
            if kind == "macro_expansion_decl":
                # A file can have several `#Preview`s without a name.
                key += f" {sum(item.node == kind for item in result) + 1}"
            result.append(Declaration("other", key, text, name_of(node), node=kind, line=line, start=start, owner=owner))
    return result


def flat(items):
    for item in items:
        yield item
        yield from flat(item.members)


def main(files):
    """The type that starts the app, or None if that is main.swift."""
    return next((item for items in files.values() for item in flat(items) if item.main), None)


def takes_over(files):
    """Whether a new version of the app can go on where the one that runs is. One with an application
    delegate or a main.swift has done things as it opened that nothing repeats."""
    app = main(files)
    return bool(app and "App" in conformances(files, app.name)
                and not any("ApplicationDelegateAdaptor" in item.text for items in files.values() for item in flat(items)))


def reached(before, now):
    """The types whose users have to be compiled again, going by what was edited. A guess that saves
    time: the compiler finds out by itself what it leaves out."""
    found = set()
    for file in set(before) | set(now):
        old, new = ({item.key: item for item in flat(files.get(file, []))} for files in (before, now))
        for key in set(old) | set(new):
            was, item = old.get(key), new.get(key)
            if was and item and (item.kind == "body" or was.head == item.head and code(was.text) == code(item.text)):
                continue
            item = item or was
            if item.kind != "import" and not (was and item.kind == "type" and was.head == item.head):
                found.add((item.owner or item).name.split(".")[-1])
    return found - {""}


def unseen(before, now, texts, texts_now):
    """Whether a file changed where its declarations do not show it, or only in their order."""
    def shown(items):
        return sorted((item.key, item.head if item.kind == "type" else code(item.text)) for item in flat(items))

    return any(text != texts.get(file, "") and shown(before.get(file, [])) == shown(now[file])
               for file, text in texts_now.items())


def inherited(item):
    """What a type's declaration, or an extension, says it conforms to."""
    listed = item.head.partition(":")[2].partition(" where ")[0]
    return {part.strip().split(".")[-1] for part in listed.split(",") if part.strip()}


def conformances(files, name):
    return set().union(*(inherited(item) for items in files.values() for item in flat(items)
                         if item.kind == "type" and item.name.split(".")[-1] == name.split(".")[-1]))


def may_conform(item, files):
    """Whether a new member could be what a protocol of its type asks for. The conformance is in the
    app's module, and does not see what a patch adds."""
    return item.name in FILLED_IN or bool(item.owner and conformances(files, item.owner.name) - PLAIN)


def replaceable(item, files):
    # What makes UIKit's objects ran when they were made. A whole version makes them again.
    if item.owner and any(name.startswith("UI") for name in conformances(files, item.owner.name)):
        return False
    # Only a view's body may become another type while the app runs: the runtime erases it.
    opaque = re.search(r"\bsome\s+(\w+(?:\.\w+)*)", item.head)
    return not (opaque and opaque[1].split(".")[-1] != "View")


def labels(text):
    """`f(a b: Int, _ c: X)` as `(a:_:)`."""
    depth, parts, current = 0, [], ""
    for before, char in zip(" " + text[text.index("("):], text[text.index("("):]):
        if char in ")]}" or (char == ">" and before != "-"):
            depth -= 1
            if depth == 0:
                break
        if char == "," and depth == 1:
            parts.append(current)
            current = ""
        elif depth:
            current += char
        if char in "([{<":
            depth += 1
    if current.strip():
        parts.append(current)
    return "(" + "".join(re.sub(r"^(@\w+\s+)*", "", p.strip()).split(":")[0].split()[0] + ":" for p in parts) + ")"


def patch(running, now, touched):
    """What to compile for the edit: {file: [(type it is in, declaration, whether it replaces one)]}.

    `touched` names what earlier patches replaced. Those are part of every later patch, so that the
    first version comes back too.
    """
    files, replaced = {}, set()
    if main(now) and "App" not in conformances(now, main(now).name):
        raise Whole("a UIKit app shows an edit once it has opened again")
    if set(running) != set(now) and set(running) - set(now):
        raise Whole("a file was removed")
    for file, items in now.items():
        before = {item.key: item for item in flat(running.get(file, []))}
        after = {item.key for item in flat(items)}
        if len(before) != len(list(flat(running.get(file, [])))) or len(after) != len(list(flat(items))):
            raise Whole("two declarations look the same")
        gone = [key for key, item in before.items() if key not in after and item.kind != "import"]
        if gone:
            raise Whole(f"{gone[0]} was removed or changed")
        out = []

        def visit(items, new):
            for item in items:
                was = before.get(item.key)
                where = item.owner.path if item.owner else None
                if item.kind == "import" or new:
                    continue
                if item.kind == "type":
                    if was is None:
                        if any("PreviewProvider" in inherited(made) for made in flat([item])):
                            raise Whole(f"{item.name} has a new preview")
                        if item.node == "extension_decl":
                            if ":" in item.head:
                                raise Whole(f"{item.name} conforms to something new")
                            if any(may_conform(member, now) for member in item.members):
                                raise Whole(f"{item.name} has something new")
                        out.append((where, item, False))
                    elif was.head != item.head:
                        raise Whole(f"the declaration of {item.name} changed")
                    else:
                        visit(item.members, False)
                    continue
                if was and code(was.text) == code(item.text) and (file, item.key) not in touched:
                    continue
                if item.kind != "body" or not replaceable(item, now):
                    raise Whole(f"{item.key} changed")
                if was is None and may_conform(item, now):
                    raise Whole(f"{item.key} is new")
                if was:
                    replaced.add((file, item.key))
                out.append((where, item, was is not None))

        visit(items, False)
        if out:
            files[file] = out
    return files, replaced


MODIFIERS = re.compile(r"\b(private|fileprivate|public|internal|open|override|final)(\(set\))?\s+")


def render(files, now, module, number):
    """The Swift source of a patch."""
    result = {}
    for file, changes in files.items():
        lines = [f'@_private(sourceFile: "{file.name}") import {module}']
        lines += [item.text for item in now[file] if item.kind == "import"]
        for where, item, replaces in changes:
            text = item.text
            if replaces:
                target = item.name + (labels(text[text.index(item.name):]) if item.node == "func_decl" else "")
                head, body = text.split("{", 1)
                head = re.sub(r"\b(var|func)\s+" + re.escape(item.name) + r"(?!\w)",
                              lambda found: f"{found[1]} __hot{number}_{item.name}", MODIFIERS.sub("", head), count=1)
                text = f"@_dynamicReplacement(for: {target}) {head}{{{body}"
            # The lines that it has in the source.
            text = f'#sourceLocation(file: "{file.name}", line: {item.start})\n{text}'
            lines.append(f"extension {where} {{\n{text}\n}}" if where else text)
        result[file] = "\n".join(lines) + "\n"
    return result


def moved(before, now):
    """Where the lines of a text are in its next version: [the first line, by how many lines it and those
    after it moved]. A line that is gone counts as part of what is before it."""
    one, other = before.splitlines(), now.splitlines()
    same = len(os.path.commonprefix([one, other]))
    moves = [[1, 0]] + [[same + block.a + 1, block.b - block.a] for block in
                        SequenceMatcher(None, one[same:], other[same:]).get_matching_blocks() if block.size]
    return [move for index, move in enumerate(moves) if move[1] != (moves[index - 1][1] if index else 0)]


def marked(before, marks, top, now):
    """A number for each line of a text, which the line keeps while edits move or change it. `marks` are those
    of the text before, and `top` is the highest that there was. Returns the same three for the text now.

    Where an edit leaves open which line became which, the new ones count as other lines.
    """
    if before == now:
        return now, marks, top
    # A line that moves into another block is still the same.
    one, other = ([line.strip() for line in text.splitlines()] for text in (before, now))
    result = []
    for kind, first, last, start, stop in SequenceMatcher(None, one, other).get_opcodes():
        if last - first == stop - start:
            result += marks[first:last]
            continue
        alike = [(old, new) for old in range(first, last) for new in range(start, stop)
                 if SequenceMatcher(None, one[old], other[new]).ratio() > 0.6]
        for new in range(start, stop):
            found = [old for old, line in alike if line == new]
            if len(found) == 1 and sum(old == found[0] for old, _ in alike) == 1:
                result.append(marks[found[0]])
            else:
                top += 1
                result.append(top)
    return now, result, top


def shifts(marks):
    """The same as `moved` has it: [the first line, by how much its mark and those after it differ from their lines]."""
    found = [[line, mark - line] for line, mark in enumerate(marks, 1)]
    return [move for index, move in enumerate(found) if move[1] != (found[index - 1][1] if index else 0)]


def forgotten(running, now):
    """Stored properties whose value should start over: they, or what they start from, were edited."""
    before = {(file, item.key): item for file, items in running.items() for item in flat(items)}
    changed, stored = set(), {}
    for file, items in now.items():
        for item in flat(items):
            was = before.get((file, item.key))
            edited = was is not None and code(was.text) != code(item.text)
            if item.kind == "stored":
                stored[path_of(item)] = item
                if edited:
                    changed.add(path_of(item))
            elif edited and item.kind == "body" and item.name != "body":
                changed.add(path_of(item))
    while True:
        words = {name.split(".")[-1] for name in changed}
        more = {name for name, item in stored.items() if name not in changed
                and words & set(re.findall(r"\w+", item.text.partition("=")[2]))}
        if not more:
            return sorted(changed & set(stored))
        changed |= more


def path_of(item):
    return (item.owner.path + "." if item.owner else "") + item.name


def hidden(item):
    """Whether only the declaration around it can name a type."""
    return bool(item and (item.owner and re.match(r"(@?\w+ )*private\b", item.head) or hidden(item.owner)))


def register(items, index, file=""):
    """What tells the runtime about the types, shared values and older previews in one file.

    Each type speaks for its own members, because nothing else can name the private ones.
    """
    groups = {}
    for item in flat(items):
        if hidden(item.owner) or (item.owner and item.owner.generic):
            continue
        if item.kind == "type" and item.node not in ("extension_decl", "protocol") and not item.generic:
            line = f'hot.type("{item.path}", {item.path}.self)'
            if "PreviewProvider" in inherited(item):
                title = re.sub(r"_?Previews?$", "", item.name) or item.name
                line += f'; hot.preview("{file}", {item.line}, "{title}", {item.path}.self)'
        elif (item.kind == "stored" and (item.static or not item.owner) and "," not in item.key and item.name
              and "@TaskLocal" not in item.text):
            path = path_of(item)
            store = f"hot.merge(old, object: {path})" if item.constant else f"hot.merge(old, into: &{path})"
            line = f'hot.value("{path}", {{ {path} }}, {{ old in {store} }})'
        else:
            continue
        groups.setdefault(item.owner.path if item.owner else "", []).append(line)
    calls, text = groups.pop("", []), ""
    for number, (owner, lines) in enumerate(groups.items()):
        name = f"__hotFile{index}Part{number}"
        calls.append(f"{owner}.{name}(hot)")
        body = "".join(f"        {line}\n" for line in lines)
        text += f"extension {owner} {{\n    @MainActor static func {name}(_ hot: __Hot) {{\n{body}    }}\n}}\n"
    body = "".join(f"    {line}\n" for line in calls)
    return f"\n@MainActor func __hotFile{index}(_ hot: __Hot) {{\n{body}}}\n{text}"


def entry(files):
    """The file each version of the app gets, through which the page runs it."""
    app = main(files)
    starts = f"""
@_expose(wasm, "tether_hot_launch")
@_cdecl("tether_hot_launch")
public nonisolated func __hotLaunch() {{ MainActor.assumeIsolated {{ {app.path}.main() }} }}
""" if app else ""
    if takes_over(files):
        starts += f"""
@_expose(wasm, "tether_hot_take_over")
@_cdecl("tether_hot_take_over")
public nonisolated func __hotTakeOver() {{ MainActor.assumeIsolated {{ _tetherHotTakeOver({app.path}.self) }} }}
"""
    calls = "".join(f"        __hotFile{index}(hot)\n" for index, file in enumerate(files) if file.name != "main.swift")
    return f"""import SwiftUI
{EXPRESSIONS}
@MainActor struct __Hot {{
    func type(_ name: String, _ type: Any.Type) {{ _tetherHotType(name, type) }}
    func value(_ name: String, _ get: @escaping @Sendable @MainActor () -> Any,
               _ set: @escaping @Sendable @MainActor (Any) -> Void) {{
        _tetherHotValue(name, get, set)
    }}
    func preview<P: PreviewProvider>(_ file: String, _ line: Int, _ name: String, _ type: P.Type) {{
        _tetherHotPreview(file, line, name, type)
    }}
    func merge<T>(_ old: Any, into value: inout T) {{ _tetherHotMerge(old, into: &value) }}
    func merge(_ old: Any, object: Any) {{ _tetherHotMerge(old, object: object) }}
}}

@_expose(wasm, "tether_hot_register")
@_cdecl("tether_hot_register")
public nonisolated func __hotRegister() {{
    MainActor.assumeIsolated {{
        let hot = __Hot()
{calls}    }}
}}
{starts}"""
