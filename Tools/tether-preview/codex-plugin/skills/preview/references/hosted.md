# Hosted skill resources

Use this only when the installed skill has no path on the selected Cloud computer.
If the provider offers a file export, use it to put this skill directory in a fresh
private folder. Keep the folder outside the app. Never upload the project.

For a text-only provider with `skills.read` and the Cloud shell, use the
**listed package for this Tether Preview skill** as `pkg`, and its exact main
resource as `main`. The example uses the JavaScript tool names for those two
operations. Run it in the tool session attached to the selected Cloud computer.
It prints the path to use as `skill`. It does not run the copied files.

```js
const root = main.replace(/SKILL\.md$/, "");
if (root === main) throw Error("Expected the resource for this SKILL.md");
const read = async name => {
  let cursor, content = "";
  do {
    const page = await tools.skills__read({package: pkg, resource: root + name, cursor});
    if (typeof page.contents !== "string") throw Error("Missing skill file " + name);
    content += page.contents;
    cursor = page.next_cursor;
  } while (cursor);
  return content;
};
const command = async cmd => {
  const result = await tools.exec_command({cmd, yield_time_ms: 15000});
  if (result.exit_code !== 0) throw Error("Could not stage Tether Preview");
  return result.output.trim();
};
const quote = value => "'" + value.replaceAll("'", "'\\''") + "'";
const dir = await command("umask 077 && mktemp -d");
const put = async (name, contents) => {
  const path = quote(dir + "/" + name);
  for (let i = 0; i < contents.length;) {
    let end = Math.min(i + 24000, contents.length);
    if (end < contents.length && /[\uD800-\uDBFF]/.test(contents[end - 1])) end--;
    await command("umask 077 && printf %s " + quote(contents.slice(i, end)) + " >> " + path);
    i = end;
  }
};
const helper = await read("scripts/prepare.py");
await command("mkdir -m 700 " + quote(dir + "/scripts"));
await put("scripts/prepare.py", helper);
for (const file of ["scripts/measure.py", "scripts/profiles.json", "scripts/portal.patch"]) {
  await put(file, await read(file));
}
text(dir);
```

Read all pages of the four text resources. Keep the helper and its revision
unchanged. If staging fails, report the missing capability or file. Leave the
existing app open. The setup helper builds Tether from the pinned public
source on first launch. A measurement only uses the local preview cache.
