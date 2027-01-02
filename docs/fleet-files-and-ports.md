# Files, ports and adb of a held device

An agent that holds a virtual device through a Fleet hub can use files, ports and, on an emulator
that is deleted after the hold, adb for the length of that hold. What it can do inside the device,
such as reading logs or running a command in an emulator, is in
[Work inside the held device](fleet-device-control.md#work-inside-the-held-device).

- **Files.** Keep files on the Mac that runs the device: put a file or a folder there, copy it into
  an app's data folder, pull an app file back, add a photo or video to the device, or install an app
  from it.
- **Ports.** Connect `localhost` ports of the device with the agent's own machine: apps on the
  device reach a development server there, or a private host that machine reaches, and programs there
  reach a server on the device.
- **adb.** Use `adb`, Gradle, Maestro or Appium of the agent's own machine on a held Android
  emulator, as if it ran there. Only an emulator that is made for one hold and deleted after it has
  adb ([why](#why-only-a-disposable-emulator)).

All of it belongs to the hold. Use the `sessionId` returned for the current connection. A file
request for another session is refused before it can change this hold's files, adb server or port
rules.

When the hold ends for any reason, the Mac stops every transfer, connection
and adb command, closes the ports, deletes the files and only then lets the next person or agent who
comes through the hub have the device. Files and ports are for simulators and Android emulators; a
physical device is refused.

When someone at the Mac takes the device over, its ports stay open until that cleanup is done:
normally less than 3 seconds, and up to about 23 when an emulator does not answer.

All three are off until three people turn them on, each on its own:

1. **The Mac's owner** starts the Mac with `--fleet-agent-files`, `--fleet-agent-ports` or both next
   to `--fleet-agent-access`: `tether serve --hub <origin> --fleet-agent-access --fleet-agent-files
   --fleet-agent-ports`, or the same flags on `tether hub serve --join`. In the Mac app, **Allow
   Files for Held Devices** and **Allow Ports of Held Devices** are below the Fleet agent switch in
   the remote settings while agents are allowed. Like that switch they are not remembered, and
   changing one joins the hub again, which ends the holds of that Mac.

   adb has an option of its own, `--fleet-agent-adb`, for a
   [single-use Android worker](fleet-disposable-workers.md#disposable-workers) alone: `tether serve`
   with `--fleet-agents-only` and `--fleet-emulator`, an Android baseline or `--fleet-create` with
   rules for Android, or
   [`tether-fleet worker serve`](fleet-configuration.md#an-android-worker-without-a-mac) on a Linux
   machine, whose emulators then have no network ([why](#why-only-a-disposable-emulator)). A supervisor passes on what `limits.offer` in
   [the workers file](fleet-configuration.md#the-workers-file) names. Tether refuses to start with the
   option on any other device, and the Mac app has no switch for it. It is the owner's approval of
   everything an agent does inside that emulator: a shell installs apps, clears data and changes
   settings, and nobody is asked again. adb and commands can show and record the screen, also where
   `screen` is not allowed or the Mac runs with `--watching off`.
2. **The hub's operator** decides per pool. Without `device-pools.json`, or for a pool row without
   `allow`, a device offers what its Mac offers. A row with `"allow": []` offers nothing, and
   `"allow": ["files"]` offers files only, so a pool with a list has to name `"ports"` as well,
   `"commands"` for [commands in an emulator](fleet-device-control.md#run-a-command-in-an-emulator),
   `"adb"` for [adb](#adb-on-a-held-emulator),
   `"screen"` for [the live screen](fleet-device-control.md#show-a-held-device-in-your-own-program) and
   `"egress"` for [an emulator's web traffic](#lead-an-emulators-web-traffic-through-your-machine).
   See
   [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool).
3. **The agent's operator** runs Fleet MCP with `--allow-files <folder>`, `--allow-ports`,
   `--allow-adb` or several of them next to `--allow-devices`: `tether mcp fleet
   https://hub.example.com --allow-devices --allow-files ./device-files --allow-ports`. The folder
   must exist, and every local path the agent names stays inside it. `tether-fleet device connect`
   takes the same options for a hold
   from the [shell](fleet-cli.md#files-and-ports-from-the-shell). `--allow-ports` decides about every
   port of the agent's machine, whoever asks: without it `adb forward` and `adb reverse` are refused
   too, also where the Mac and the pool allow ports.

The device list shows what each device offers in `capabilities` (`files`, `ports`, `adb`, `egress`),
and `--capabilities adb` waits for one with adb. The hub computes it from the Mac's offer and the
pool, never from what the Mac's device row claims.

## The `device_files` tool

With `--allow-files`, Fleet MCP offers `device_files` for the device the agent holds. Each call
takes an `action`:

| Action | What it does |
| --- | --- |
| `list` | The entries of this hold, with their kind and size, and the bytes they use. |
| `put` | Copies `path` (a file or a folder in the `--allow-files` folder) to the entry `name`. `replace` overwrites an entry. With `url` instead of `path`, the file is [downloaded first](#a-file-or-a-build-from-a-web-address). |
| `get` | Copies the entry `name` to `path` in the `--allow-files` folder. `offset` and `length` read part of a file. |
| `delete` | Deletes the entry `name`. |
| `push_app` | Copies the file entry `name` into the data folder of the app `app`, at `path`. A file it replaces in the app is not kept anywhere. |
| `pull_app` | Copies the file at `path` in the data folder of the app `app` to the entry `name`. |
| `add_media` | Adds the file entry `name` to the device's photos. |
| `install` | Installs the entry `name` (an `.app` folder for a simulator, an `.apk` for an emulator). Like every install it needs approval at the Mac or the Mac's `--allow`. |

Entry names are 1 to 128 letters, digits, spaces and `. _ + @ -`, without folders, and do not start
with `.` or `-`. `app` is a plain bundle identifier or package name, such as
`com.example.lakeside`, and `path` holds no control characters and none that change the direction of
text, so that the question at the Mac reads as it was asked.

`push_app` asks the person at the Mac, as `write_app_file` does for any agent, and the question
names the entry, never its folder on the Mac. A Mac that runs with `--allow write_app_file` lets
it through without asking. `pull_app` and `add_media` ask nothing. Each of them
runs one call on the held device and nothing else: the agent cannot reach any other tool, device or
file of the Mac through them. On an Android emulator, `push_app`, `pull_app` and `add_media` copy at
most 64 MiB.

While the device works on `push_app`, `pull_app`, `add_media` or `install`, the Mac says so every
10 seconds, and Fleet MCP waits up to 30 minutes for the outcome. `push_app`, `add_media` and
`install` are refused while a flow capture is open, before anything is sent, since they change the
device under the capture; an install through files also ends the connection's record of the
installed build, so a flow checks it again.

The Mac discards an incomplete upload. A replacement takes the old entry's place only after all
its bytes arrive and the checksum matches. A completed change can still lose its reply. The tool
never repeats a call. If the outcome is unknown and the hold is still open, call `list` and check
the device before trying again. A later hold starts with its own empty file list. Copies you
downloaded to your computer stay there.

A `list` or `get` changes nothing on the Mac and can be asked again. A cancelled call keeps the
hold, except while Fleet MCP was still asking the hub for a channel, which ends it.

## A file or a build from a web address

`device_files` takes `url` instead of `path` for a `put`, and `connect_device` takes `installUrl`
to install an `.apk` on the emulator it holds. The computer that runs Fleet MCP (or
`tether-fleet`) downloads the file and then sends it the way a local file goes. The hub and the
Mac never fetch anything.

Use the approved APK address and set `APK_SHA256` to its expected SHA-256 digest.
The second command needs file access. Use an existing, empty folder for this test.
If you only need to install the APK, omit `--allow-files ./device-files`.

```sh
tether-fleet device connect phone --platform android --allow-installs \
  --install-url https://example.com/builds/app.apk --sha256 "$APK_SHA256" \
  --allow-files ./device-files
tether-fleet device files put --url https://example.com/seed/cabins.json --name phone
```

```json
{"match":{"platform":"android"},"installUrl":"https://example.com/builds/app.apk"}
```

- The address is `https` and carries no user name or password, and so is each of at most five
  redirects. A token in its query is sent to that server and written nowhere; on a command line
  other programs of the same computer can read it in the process list.
- The server's name is resolved on this computer and the connection goes to an address that was
  checked, again after each redirect. A name that leads to this computer, a private or
  link-local network or any other address that is not public is refused, unless the operator
  started Fleet MCP with `--allow-private-downloads` (for a shell hold, `device connect` takes
  it). No HTTP proxy is used, and certificates are checked against the computer's own trust.
- With `sha256` (`installSha256` at connect, `--sha256` on the command line), a file with another
  digest is not sent.
- The most that is downloaded is what the channel takes: 2 GiB for a file, 512 MiB for an `.apk`.
  A download takes at most 10 minutes, and on a hold that already runs it ends a minute before the
  hold would be released as idle (4 minutes by default).
- `put` needs `--allow-files`, as for a local file. `installUrl` needs `--allow-installs`, and the
  Mac and its pool must offer [files of held devices](#files-ports-and-adb-of-a-held-device), which
  carry the package.
- The package is downloaded before anything is claimed or booked. If the download fails, no
  device is held. If sending or installing it fails, the hold ends and `installed` in the answer
  says whether anything may be on the device. Installing needs approval at the Mac as ever.

Use `installUrl` or `--install-url` only with explicit permission for that APK. Fleet
MCP and the CLI limit a match to `platform` `android` and `kind` `emulator` and keep your other
filters. A conflicting kind or platform stops the request before download. For a direct
MCP request, Fleet checks the session and each approved alternative against the current
device list before it downloads the APK or gives up a place in line. Every target must
be an Android emulator with a current revision. If you omitted the revision of a single
device, Fleet uses the revision it just checked. A booking must
confirm both fields before attachment. If the hub leaves either out, check its version.
A refusal before attachment leaves a booking you supplied with its original owner.
An explicit session never falls back to a different device. With `--share-live`, the APK installs
before Watch starts. If the Mac confirms installation and Watch then fails, Fleet MCP
reports `installed: true` and ends the hold. Do not repeat the install.
This leaves the library unchanged. Never substitute a URL for an approved library build ID.

`installUrl` takes an `.apk` only, so it works on Android emulators. A simulator's build is a
folder, which one address cannot name: upload it to the hub's library and install it with
`install_app`.

## The `device_ports` tool

With `--allow-ports`, Fleet MCP offers `device_ports` for the device the agent holds. Each call
takes an `action`:

| Action | What it does |
| --- | --- |
| `reverse` | Leads the device's `localhost:devicePort` to `localhost:localPort` on the agent's machine, for the apps of the device. Without `localPort` it is the same number. With `host` instead, as `api.internal:443`, it leads to that host ([below](#reach-a-private-host-from-the-app)). |
| `forward` | Leads `localhost:localPort` on the agent's machine to `localhost:devicePort` on the device. Without `localPort` a free port is chosen; the answer says which. |
| `list` | The rules of this hold, whether each is open, and why one ended or why its last connection went nowhere. |
| `metro` | With permission, check the local Metro listener on 8081 and open or verify the private reverse rule for that port. Takes only `sessionId` and `action`. |
| `close` | Ends the rule of `devicePort` in the `direction` given (`reverse` or `forward`), with its connections. |
| `egress_on`, `egress_off` | With `--allow-egress`, leads the web traffic of a disposable Android emulator through the agent's machine, and ends that ([below](#lead-an-emulators-web-traffic-through-your-machine)). |

A device port is 1024 to 65535. On the agent's machine Tether only listens on and connects to
`127.0.0.1` and `::1`, never another address, except for the hosts `--allow-hosts` names and what
`--allow-egress` opens. On a Mac, a simulator's port is reached the same way.
Nothing is published on a network.

Rules end with `close`, with the hold, when the connection to the hub is lost, and when the device
ends one, as when it restarts. A rule that ended stays in the list with the reason. None is opened
again by itself: the agent asks again.

What goes through a port does not keep the hold from going idle: a page that reloads by itself would
otherwise hold a device for good. Opening and closing a rule counts, as every other call does.

### Reach a development server from the app

The device list and `devices explain` show `metro.mechanism`, `prerequisites`,
`preparation` and `next`. On a reserved booking, check `device.metro` again, including
after a lost reply. A route marked `reverse` and `unprepared` still needs a listener and
a rule on the actual hold. An operator label such as `metro=yes` cannot establish either.
If the route is `unavailable`, choose an offer whose host, pool and any simulator sandbox
allow port 8081. An older host can offer ordinary rules without confirming that specific port.

With Fleet MCP and `--allow-ports`, connect the device and start Metro on the runner.
With permission, call `device_ports` with the held `sessionId` and `action` set to `metro`.
It asks only loopback port 8081 for `/status` and checks for `packager-status:running`
without following redirects. It reports `prepared` only after that check and confirmation
of the matching reverse rule. A different rule on that port stays in place. The check
does not prove the device is booted or the app can load a bundle. If needed, boot the
device and check Metro again before launching the app. The hub reports `check_client` while attached
because only that client can verify its listener. A restart or lost hold can end a rule.
Check the current hold before relying on it again.

A React Native app asks `localhost:8081` for its code. With Metro running on the agent's machine:

```sh
tether-fleet device connect phone --platform ios --allow-ports --allow-installs
tether-fleet device reverse 8081
tether-fleet device install 42
tether-fleet device launch com.example.lakeside
```

An API the app expects at `localhost:3000` and that runs on port 4000 is
`tether-fleet device reverse 3000:4000`. The app must use `localhost` or `127.0.0.1`: a rule changes
nothing for any other address. Open the rule before the app starts, and note that an iOS app needs
App Transport Security to allow plain HTTP to `localhost`, as with a server on the Mac itself.

### Reach a private host from the app

A staging API that only the agent's machine reaches, through a company network for example, answers
no device in a lab. A port rule can lead there through that machine, when its operator listed the
host at the start:

```sh
tether-fleet device connect phone --platform ios --allow-ports --allow-hosts api.internal:443
tether-fleet device reverse 8443:api.internal:443
```

The app then finds the API at `localhost:8443`. It has to be built or set up for that address, and
with HTTPS the certificate still names `api.internal`: a rule carries bytes and changes none.

`--allow-hosts` takes a list, `HOST[:PORT],…`, of at most 64 hosts. Without a port it allows every
port of the host. The only wildcard is a leading `*.`: `*.example.com` allows every name below
`example.com`, and not `example.com` itself. An address is written in full, IPv6 in brackets. Fleet
MCP takes the same option, and `device_ports` then has a `host` for `reverse`.

- The list is checked on the agent's machine, for the rule and again for each connection. The name
  is looked up there for each connection, and the connection goes to the address that was checked.
- Whatever the list says, a rule never leads to the agent's machine itself, to link-local and
  multicast addresses, or to those where cloud providers hand out a machine's credentials, such as
  `169.254.169.254`. For a server on the agent's machine, name its port only.
- The Mac and the hub see the device's port, never the host. What the app sends passes through both,
  as with any rule: use TLS where they should not read it.

### Lead an emulator's web traffic through your machine

A rule for a private host needs an app that asks `localhost`. An app that keeps its real addresses
can reach the same hosts when the whole emulator uses the agent's machine as its proxy:

```sh
tether-fleet device connect phone --platform android --capabilities egress \
  --allow-ports --allow-egress --allow-hosts 'api.internal:443,*.example.com'
tether-fleet device egress on
tether-fleet device egress off
```

Over MCP these are the actions `egress_on` and `egress_off` of `device_ports`, offered when the
server runs with `--allow-ports --allow-egress`.

`egress on` opens a port rule and sets the emulator's system proxy to it. Tether on the agent's
machine answers as that proxy, for plain HTTP and for the `CONNECT` tunnels that HTTPS and
WebSockets use. It opens no port on the agent's machine, so no other program there can use it.
HTTPS stays encrypted between the app and its server: the proxy sees the host, not what is asked for.

Only an Android emulator that is deleted when its hold ends can do this, on a Mac whose owner turned
on `--fleet-agent-ports` and neither the Mac nor its pool has [a list of
ports](#allow-only-some-ports). Such a device lists the capability `egress`. The setting goes with
`egress off`, with the hold, and at the latest with the emulator itself, so no later holder meets it.
An emulator that stays on its Mac has apps of its owner in it, whose traffic is not the agent's to
see. A simulator has no network of its own, it shares the one of its Mac, so a proxy there would
be a proxy for the Mac.

What does not go through it:

- **Raw sockets, UDP and QUIC.** A system proxy carries HTTP and HTTPS only. DNS lookups that an app
  makes itself, gRPC over a socket of its own, push connections and calls keep the emulator's
  own way out.
- **Apps that ignore the setting.** Most HTTP libraries and web views follow it, and an app may be
  built not to. Some read it only when they start, so start the app after turning egress on.

So this makes private hosts reachable. It is no wall around the app: to keep an app from reaching
anything else, use a network that does not let it.

What goes through, and where it may lead:

- **Without `--allow-hosts`,** it leads to every host the agent's machine reaches, its private
  network included. With the list, only to those hosts, and every other request is refused, those
  of the system's own services too.
- **Never** to the agent's machine itself, to link-local, multicast or cloud metadata addresses,
  as [with a rule](#reach-a-private-host-from-the-app).
- **`localhost` in an app** normally means the emulator. Android sends requests for it to
  the proxy as well, where they are led to the `reverse` rule of that port, when there is one, and
  refused otherwise. A server inside an app is not reached that way while egress is on.
- **The traffic of the system** and of Google's services goes the same way as that of the app
  under test.

The list decides where a connection goes, not what is asked for there. An app is told that a request was
refused and not why; `device ports` shows the host of the last one. Recording the
emulator's traffic in Tether uses the same setting, so only one of the two can be on.

### Reach a server on the device

An app that serves its own debugging page on port 9000:

```sh
tether-fleet device forward 9000:9000
curl http://localhost:9000/
```

The connection is refused by the device while nothing there listens on the port. On the agent's side
that looks like a server that closes at once, and `tether-fleet device ports` says why.

### Two devices with the same port

Each emulator has its own `localhost`, so many holds can reverse port 8081 at once. The simulators
of one Mac share the Mac's. Two holds on one Mac can still reverse the same port, and each app
reaches its own agent, because Tether asks for every connection which simulator it came from. Only
one program can have a port there, though: when something else on the Mac listens on it, another
Tether process included, `reverse` answers `port_in_use`, and says nothing about what it is. On a
simulator it answers the same for the ports that adb, the Android emulators and Tether itself use on
a Mac, also while they are free, so that a rule never keeps one of them from starting.

### Allow only some ports

The owner of a Mac and the operator of the hub can each narrow which ports of a held device a rule
may name. A list holds at most 32 entries, each a port from 1024 to 65535 or a range such as
`3000-3999`:

- on the Mac, `--fleet-agent-port-list 8081,3000-3999` next to `--fleet-agent-ports`, with
  `tether serve --hub` or `tether hub serve --join`;
- on the hub, `"limits": {"ports": [8081, "3000-3999"]}` on a Mac's row in `device-pools.json`,
  where an empty list allows no port.

A rule has to be allowed by both lists. For `forward` that is the port on the device; for `reverse`
it is the port the device connects to, not the port on the agent's machine. Another port is refused
with `port_not_allowed`, and the answer names what each list allows. A list only narrows: the ports
of adb, of the emulators and of Tether stay refused when a list names them. Where either list exists,
no device offers [`egress`](#lead-an-emulators-web-traffic-through-your-machine), which carries every
port at once.

A simulator [in a sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox) narrows `reverse` once
more: its apps reach only the ports its target names, so another one is refused the same way.

The Mac checks both lists. A hub whose pool names ports therefore gives no ports to a Mac that runs a
Tether version without this check. Without a list every port from 1024 is allowed, as before.

## adb on a held emulator

With `--allow-adb`, Tether opens an adb server of its own on the agent's machine that knows one
device, the held emulator, and prints the environment that leads the tools there:

```sh
tether-fleet device connect build --platform android --capabilities adb \
  --allow-adb --allow-ports
eval "$(tether-fleet device adb)"
adb install app-debug.apk
adb shell am start -n com.example.lakeside/.MainActivity
adb logcat -d
./gradlew connectedDebugAndroidTest
tether-fleet device disconnect
```

| Variable | Value |
| --- | --- |
| `ADB_SERVER_SOCKET` | `tcp:127.0.0.1:<port>`, for `adb` itself |
| `ANDROID_ADB_SERVER_PORT` | The port alone, for Gradle and other tools that speak to the server themselves |
| `ANDROID_SERIAL` | The device's serial there, `tether-<port>` |

Set them in the shell that runs the tools and not for good: they lead every `adb` command there to
the held device. `device adb` writes them for `sh`. While it is open,
[`tether-fleet device env`](fleet-cli.md#hold-a-device-from-the-shell) writes them too, for another
shell or with `--shell fish`, `powershell` or `json`. Through Fleet MCP the tool `device_adb` returns
the same variables. It takes no command: it is for a build or a test runner the agent starts on its
own machine, and the agent's other tools act on the device as before.

The server lasts as long as the hold. When the connection to the hub was lost, the hold can go on
while the server is gone: ask for adb again, which gives a new port. With `ADB_SERVER_SOCKET` set,
`adb` then says that it cannot connect, and does not start a server of its own.
`adb -P <port>` would start one there once the hold ended, so use the variables.

What works, and what does not:

| Command | |
| --- | --- |
| `shell`, `exec-out`, `install`, `uninstall`, `push`, `pull`, `sync`, `logcat`, `bugreport`, `jdwp` | Work. A command's own text is at most 16 KiB. |
| `forward tcp:…`, `reverse tcp:…`, with `--list`, `--remove`, `--no-rebind` | Work where the hold has ports too, with `--allow-ports` here. They are [port rules](#the-device_ports-tool) of the hold, with the same limits, and `device ports` lists them. Only `tcp:` on both sides. A port of the device has one rule: `forward tcp:0` for a port that has one answers with its local port. |
| The device's local sockets (`localabstract:` and the like) | Work for a tool that opens them through the server. `adb forward` to one does not. |
| `devices`, `get-state`, `wait-for-device` | Answer for the held device alone. |
| `reboot`, `root`, `unroot`, `remount`, `tcpip`, `usb`, `sideload` | Refused: they restart or reconfigure the daemon the hold depends on. On an image that allows it, `adb shell su 0 <command>` runs one as root. |
| `connect`, `disconnect`, `pair`, `kill-server`, `emu`, other serials | Refused, or without effect: the server has one device. |

A running shell, install or copy counts as activity for the hold's idle limit, for at most 30
minutes; after that, and for a debugger or a port, only starting and ending one counts. The
`--idle` option of `tether-fleet device connect` counts `tether-fleet` commands and not adb.

Once adb was used, Tether no longer knows which build is installed, since a shell can replace it at
any time. For the rest of the hold a flow does not rely on the build that `install_app` reported, and
`restart_with_build` is refused with "This hold has not installed that build. …", also after another
`install_app`. Use `adb` for both, or restart with the build before the first adb command.

### Why only a disposable emulator

Tether passes on a [list of adb services](#how-it-works) that keeps the agent on the one device. It
is no fence inside the device. A shell leaves settings, accounts, apps, files and running programs
behind, as root on some images, and no cleanup could promise to find them all. So Tether offers adb
only where the whole device is deleted after the hold. The hub and the Mac each check that. For the
same reason such a device cannot be [saved](fleet-disposable-workers.md#save-the-device-you-hold) once
adb was used on it.

A shell must not lead out of the device either. On `localhost` of the machine that runs the emulator
listen its other emulators, and perhaps an adb server that knows real phones. So adb is offered only
where that way is closed around the emulator, outside of Android, where no shell can open it again:

- **On a Mac** the emulator's process runs in a sandbox that refuses every connection to the Mac,
  except to ports 8081 and 53 and [two of the emulator's
  own](fleet-disposable-workers.md#disposable-workers).
- **On Linux** the only way to close it is rules inside Android, which a shell can remove. A worker
  that offers adb there starts its emulators without a network. adb itself works; an app that needs a
  server does not. For that, use a worker on a Mac, or leave adb out.

## Limits

| Limit | Value |
| --- | --- |
| Port rules per hold, both directions together | 8 |
| Connections all rules of a hold carry at once | 64, apart from the transfers of files. One more is closed at once |
| A connection without traffic | has no time limit |
| adb commands per hold at once | 32. A tool's connection beyond 64 to the server on its own machine is closed |
| The text of one adb command | 16 KiB |
| One entry (a file, or a folder with everything in it) | 2 GiB |
| All entries of one hold | 4 GiB |
| Entries per hold | 200 |
| Files, folders and links in one folder entry | 20,000 |
| Free space the Mac keeps | 4 GiB, or the Mac's [`free-disk`](fleet-sessions.md#when-the-disk-fills); a write, a `push_app` or an `add_media` that would leave less is refused. For a folder the Mac counts a full disk block per file it may hold |
| Bytes one hold copies to its device with `push_app` and `add_media` | 8 GiB; a copy that was declined or never started does not count |
| A transfer that receives nothing | ends after 30 seconds |
| One operation on the device (`push_app`, `pull_app`, `add_media`, `install`) | Fleet MCP waits 30 minutes |
| The install itself, once approved | 5 minutes on a simulator, 3 minutes on an emulator |
| A copy into or out of an Android app, or into an emulator's photos | 64 MiB |
| An `.apk` to install | 512 MiB |
| Transfers at once | 128 |
| A [download by URL](#a-file-or-a-build-from-a-web-address) | `https` only, 5 redirects, 10 minutes, and no longer than a running hold may stay idle |
| Channels per hold | one at a time; a new one once the last one ended |

All holds of one Tether share one count of the free space they were promised. Two Tether processes
on one Mac, such as the app and `tether serve`, do not know of each other's transfers, so together
they can leave less than that.

A folder may hold links only when they point inside the folder. Anything else, a device file or a
link that climbs out, refuses the whole folder.

The bytes of a file transfer count as activity for the hold's idle limit, 300 seconds unless the
hub's `lease-idle` changes it, on the Mac, which tells the hub so. The bytes of a port rule do not,
and neither does an open channel with nothing moving. The pool's
`max_lease_seconds`, the token's expiry, revocation and the hub's shutdown end the hold as before,
and the files with it.

## How it works

The agent asks the hub for a channel on the connection that holds the device. The hub answers with
a key that only this token can use, once, and keeps only its hash. The agent then opens a WebSocket
at `/api/v1/lease/channel` with its token and the key in the `tether-lease-key` header. The hub asks
the Mac to open a circuit for it and joins the two. TLS ends at the hub, which forwards the bytes
without reading or keeping them; they are not encrypted from end to end. Inside, each transfer is
a separate stream, and every file ends with a SHA-256 checksum the receiver compares before it
keeps the file.

For a port, the Mac opens a stream to the agent for each connection an app makes to a reversed one,
and the agent opens one to the Mac for each connection to a forwarded one.

A program that opens the channel itself follows [the channel's format](fleet-lease-channel.md).

- **On a simulator,** apps share the Mac's loopback interface with every other program there. For a
  reversed port Tether listens on `127.0.0.1` and `::1` of the Mac and asks macOS which process has
  the other end of each connection. One that does not belong to a simulator with a rule for that
  port is closed before a byte of it is read. For a forwarded port it connects only when a process
  of the held simulator listens, and asks again once connected, before a byte goes through: a port
  that changed hands in between is closed. A process counts as the simulator's when macOS lists it
  below that simulator's own `launchd_sim`, run by the same user.
- **On an Android emulator,** Tether opens a connection of its own to the emulator's adb daemon for
  each hold and keeps its rules there. The daemon drops them when that connection closes, also when
  Tether ends without cleaning up. The Mac's adb server, and the rules other tools have there, are
  not involved. A `forward` rule never leads to the adb daemon itself, which would give a shell:
  Tether refuses port 5555 and every port the daemon's own settings name, when the rule is opened
  and again for each connection, and refuses any port while the emulator does not tell them.

For adb, the agent's machine answers what a tool asks an adb server, and sends what it asks of the
device to the Mac, one stream per command. The Mac opens these services and no other:
`shell` and `exec`, `sync`, `abb` and `abb_exec` (installs), `jdwp` and `track-jdwp`, the device's
local sockets, and `tcp:<port>` with the checks of a `forward` rule and only where the hold has ports.
A service that names a host, `reverse:`, which would open the Mac's own `localhost` to the device,
and anything unknown never reaches the emulator. On a Mac the services run on a connection of the
hold's own to the emulator's daemon, signed with the key Tether made for that one emulator. An
emulator with a Play Store image keeps the Mac's own adb key, because native suites that
`tether-fleet run` starts on the same worker sign in with it; such an image gives nobody root, so a
shell there cannot take the daemon's place and choose what that key signs. On a Linux worker the
services go through the private adb server Tether starts for that one emulator. The adb server that
other tools use on that machine is not involved in either case.

On the Mac the files of each hold live in a folder of their own, readable only by the macOS user
that runs Tether, under `Fleet/Lease Files` in that user's Tether folder. The Mac runs one operation
on the device at a time for each hold. A build that the hub sends, with `install_app` or
`restart_with_build`, is such an operation too, though it does not come through the channel. An
operation still running on the device when the hold ends is cancelled, and Tether waits up to 3
seconds for it to stop.

A device is kept from the next person or agent who comes through the hub, and reported as
unavailable, in these cases:

- **The operation did not stop in time.** The device comes back by itself once the operation has
  ended and the hold's files are deleted.
- **The files cannot be deleted.** Tether tries five more times over about 80 seconds, and again
  each time it starts. The device comes back once they are deleted.
- **The device does not confirm that the ports of the hold are closed.** Tether tries again for
  about 80 seconds, and the device comes back once it works. After that it comes back once it was
  shut down.
- **Nothing says that an install or an import into the photos is over.** The Mac's tools hand both
  to a service of the system, which may go on after the tool stopped. After a cancelled one the
  device comes back after as long as the operation may take, 5 minutes at most, or once the device
  was shut down. After one that met its own time limit it comes back once it was shut down.
- **Nothing says that a `restart_with_build` is over.** The restart shuts the device down itself and
  then starts it, so a device that is off may be about to start. After a cancelled one the device
  comes back after 5 minutes at most, and shutting it down does not help. After one that met its
  time limit it comes back once it ran again and was then shut down.

This also holds when Tether ends without cleaning up, for example in a crash. Beside each hold's
folder Tether keeps small marker files, named after a digest of the device's identifier, for the
hold and for an operation under way. A Tether that starts again deletes what ended runs left and
reads the markers of what it could not delete, or of an operation whose time has not passed. A Tether
that is stopped normally first waits up to 6 seconds for its holds to be cleaned up.

Every Mac that lets agents hold devices does this, with `tether serve` or in the Mac app, also
without `--fleet-agent-files`: the builds the hub sends are the same there. A Mac that cannot write
in its Tether folder refuses new holds.

Only the hub's side of the Mac knows about this. Someone paired directly with the Mac, or an agent
on the Mac itself, can use such a device meanwhile.

A channel asked for right after the last one closed waits up to 8 seconds for an operation the
last one started to end.

Older hubs and Macs keep working without them: an older hub forwards the request to the
Mac, which answers that the hub needs an update, and a Mac without `--fleet-agent-files`,
`--fleet-agent-ports` or `--fleet-agent-adb` is reported as not offering it.

## When something is refused

| What the agent sees | Why | What to do |
| --- | --- | --- |
| "The Mac holding this device offers neither files, ports nor adb for it. …" | The Mac runs without `--fleet-agent-files`, `--fleet-agent-ports` and `--fleet-agent-adb`, has only adb and this is no emulator, or runs an older version. For a command: the device is a simulator or stays on its Mac, or the Mac has an older version. | Ask its owner to add the flag. Run commands on [an emulator that is deleted with its hold](fleet-device-control.md#run-a-command-in-an-emulator). |
| "The Linux machine holding this device offers no files, ports or commands. …" | A [Linux worker](fleet-configuration.md#an-android-worker-without-a-mac) has the device. | Use an emulator on a Mac. For adb, ask the machine's owner to start the worker with `--fleet-agent-adb`. |
| "The hub's operator does not allow files, ports, commands or adb on these devices. …" | The pool's `allow` list names none the Mac offers. | Ask the operator to add `"files"`, `"ports"`, `"commands"`, `"adb"` or `"egress"`. |
| "This hold does not allow files. …", "This hold does not allow ports. …" (`not_allowed`) | The Mac or the pool allows only something else. For `adb forward` and `adb reverse` also: the hold was taken without `--allow-ports`. | Add `--allow-ports` and connect again, or ask the Mac's owner or the hub's operator. |
| "This hold does not allow commands. …" (`not_allowed`) | The device is a simulator or stays on its Mac, the pool's list leaves `"commands"` out, or the Mac has an older version. | Connect with `--platform android --capabilities single_use`, or ask the hub's operator. |
| "This hold does not allow adb. …" (`not_allowed`) | The device is no single-use Android emulator, or its Mac or pool does not allow adb. | Take a device with `--capabilities adb`, or ask as above. |
| "--fleet-agent-adb needs a disposable Android worker, …", "--fleet-agent-adb needs --fleet-emulator, or --fleet-create with Android: …" | Tether does not start: the option was given for a device that stays. | Add `--fleet-agents-only` with `--fleet-emulator`, an Android baseline or `--fleet-create` with rules for Android, or leave the option out. |
| "limits.offer can hold only adb here: …" | The workers file of a Linux machine offers files or ports. | Leave only `"adb"` in the list. |
| "limits.offer can hold files, ports, screen and adb. …" | The list names `"commands"`, `"egress"` or `"baselines"`. | Leave that word out. Commands need none, `"ports"` covers egress, and `save` lists what may be saved. |
| "Tether does not pass this adb command on. …" (`adb_service`) | The command restarts or reconfigures the emulator's adb, or Tether does not know it. | See [what works](#adb-on-a-held-emulator). |
| "This adb endpoint has only the device held through Tether. …" | A tool named another serial. | Use `ANDROID_SERIAL` as printed, or no serial. |
| "This adb endpoint serves one device held through Tether, …" | `kill-server`, `connect`, `disconnect`, `pair` or another command for the server itself. | Leave it out; the server ends with the hold. |
| "Tether forwards and reverses TCP ports only, …" | `adb forward` or `adb reverse` with a side that is not `tcp:<port>`. | Use a port. |
| "This adb command is too long: …" | One command's text is over 16 KiB. | Push a script and run it. |
| "This hold runs as many adb commands as it can. …" (`busy`) | 32 run at once. | End one, such as a `logcat` nobody reads. |
| "The channel to the held device ended. Ask for adb again." | The connection to the hub or the Mac was lost. | Run `tether-fleet device adb` or call `device_adb` again. |
| "End capture before opening adb, …" | A flow capture is open. | End the capture first. |
| "adb was opened on this hold and could have changed the device unseen, …" | A flow capture was asked for after `device_adb`, also when the connection to adb was lost since. | Capture on a new hold, and open adb after it. |
| "Interactive terminals are not offered. …" (`no_terminal`) | `device shell` or `run_in_guest` without a command. | Name one command with its arguments. |
| `command_timed_out` | The command ran longer than its limit and was ended. | Give it more time, up to 600 seconds. |
| `command_lost` | The emulator ended the connection first, as when a command restarts it. | Check the device before you run the command again. |
| `command_unsure` | The command was cut off and the emulator did not confirm that it ended. | It may run until the hold ends. Release the device if that matters. |
| `input_too_large` | A command reads at most 8 MiB. | Send a file through an app, or in parts. |
| `only_disposable` | The emulator stays on its Mac after the hold, and nothing could undo what a command changes. Nothing was run. | Connect with `--platform android --capabilities single_use`, or use the typed steps. |
| `insufficient_disk` | The Mac has less free space than its `free-disk`. The command, the copy or the install over adb was not started. | Ask the Mac's owner to free space. |
| "Files, ports and adb are not available on a lab phone.", or `unsupported` | The device is a physical one. | Use a simulator or an emulator. |
| "This hub cannot open files, ports or adb of a held device. …" | The hub is older than the Mac. | Update the hub. |
| "This channel key is not valid for this token, or its hold ended. …" | The key was used, belongs to another token, or the hold ended. | Ask for a channel again while holding the device. |
| "This hold has a channel open. …" | A channel is still open for this hold. | Use it, or close it first. |
| `lease_full`, `too_large`, `too_many_entries` | A limit above. | Delete entries, or send less. |
| `volume_full` | The Mac is short of space. | Ask the Mac's owner to free space. |
| "One hold copies at most 8 GiB to its device. …" (`copy_limit`) | `push_app` and `add_media` of this hold copied that much. | Release the device and take it again. |
| `port_in_use` | `reverse`: another program on the Mac, or on the emulator, listens on that port, or it is one that adb, the Android emulators or Tether use on a Mac. | Choose another device port. |
| "This port belongs to the emulator's adb, …" (`adb_port`) | `forward`: the emulator's adb daemon has this port, 5555 unless it was changed. | Choose the port of an app or service. |
| "Port … is in use on this computer. …" (`local_port_in_use`) | `forward`: a program on the agent's machine listens on `localPort`. | Choose another, or `0` for a free one. |
| "The hold on this device ended, and every port rule with it. …" (`hold_ended`) | A port command or `device_ports` came after the hold ended. The answer says why, as far as the hub does; `tether-fleet` exits with status 8. | Hold a device again, then ask for the rules again. |
| "Port rules may not use port … here. …" (`port_not_allowed`) | The Mac's `--fleet-agent-port-list` or the pool's `limits.ports` leaves the port out. | Use a port the answer names, or ask the Mac's owner or the hub's operator to add it. |
| "The pool of this Mac names the ports agents may use, …" | The pool has a port list and the Mac's Tether cannot check it. | Update Tether on the Mac, or remove the list. |
| `rule_exists`, `too_many_rules` | The hold has a rule for this port in this direction, egress is on already, or it has eight rules. | Close one first. |
| `no_rule` | `close` named a port without a rule. | Look at `list`. |
| `nothing_listening` (in the rule's note) | `forward`: no process of the device listens on the port. | Start the app or service that does. |
| "Nothing on this computer listens on localhost:…." (in the rule's note) | `reverse`: the agent's machine has no server on `localPort`. | Start it; the rule stays open. |
| "Leading a port to a host other than this computer needs `--allow-hosts` …" | The hold or the MCP server started without the option. | Its operator adds it and connects again. |
| "`--allow-hosts` does not name …" | The list has another host or port, or the rule names an address and the list a name. | Add it to the list, or name the host as the list does. |
| "… leads to this computer itself, or to a link-local, multicast or cloud metadata address, …" (also in the rule's note) | `reverse` with a host: a rule never leads there. | For a server on the agent's machine, name its port only. |
| "Leading the emulator's web traffic through this computer needs `--allow-ports` and `--allow-egress` …" | The hold or the MCP server started without the options. | Its operator adds them and connects again. |
| "This device's traffic cannot be led through your computer. …" (`not_allowed`) | The device is a simulator or stays on its Mac, its Mac does not share ports or has an older version, or the pool's list leaves `"egress"` out. | Connect with `--platform android --capabilities egress`, or ask the hub's operator. |
| `proxy_in_use` | The emulator has a proxy already, for example because Tether records its traffic. It is left as it was. | Take that proxy away, then turn egress on. |
| "The emulator did not confirm that its proxy setting is gone, …" (`proxy_left`) | The emulator did not answer when egress ended, so its apps may still ask a proxy that is gone. | Turn egress on and off again, or release the device. |
| "This computer cannot look up …", "Nothing answered at …" (in the rule's note) | `reverse` with a host: the agent's machine does not reach it. | Check the name and the network there, a VPN for example; the rule stays open. |
| `rule_ended` (in the rule's note) | The device ended the rule, as when it restarts. | Ask for the rule again. |
| "The channel to the Mac ended, …" | The connection to the hub or the Mac was lost, and the rules with it. | Ask for each rule again; a held device is still held. |
| `stalled`, `checksum_mismatch` | The transfer stopped or arrived damaged. | Send it again. |
| `bad_archive` | The folder holds a link that climbs out, or a device file. | Send only files, folders and links inside. |
| `needs_approval`, `declined` | Nobody was there to approve the install, `push_app` or first command at the Mac, nobody answered in time, or it was declined. | Ask the Mac's owner. |
| `no_app_file` | `pull_app` found no file at that path in the app. | Check the path with the app's files. |
| `not_a_file` | A file is needed and you named a folder: `push_app` or `add_media` of a folder entry, `get` of a part of a folder, or a `push_app` or `pull_app` path where the app has a folder. | Name the file inside it. |
| `not_a_folder` | A folder is needed and you named a file: an `.app` entry for `install` on a simulator that is a file, or a `push_app` or `pull_app` path that goes through a file of the app. | Name the folder, or correct the path. |
| `unknown_app` | `push_app` or `pull_app` named an app that the Mac's list of installed apps does not have. When the Mac cannot read that list, the answer is `device_failed`. | Install the app, or check its identifier in the app list (`device_app`, action `list`). |
| `sandbox_media` | Photos cannot import the entry in the simulator sandbox. | Use a simulator on a separate account without this option, or an emulator. |
| `device_limit` | On an Android emulator, the file is larger than 64 MiB, or the `.apk` larger than 512 MiB. | Send a smaller file. |
| "The channel ended before the Mac answered. Nothing was changed; ask again." | A `list` or `get` lost its channel. | Call it again. |
| "End capture before changing the device through its files. …" | A flow capture is open. | End the capture first. |
| "Another operation runs on the device. Try again when it ends." (`busy`) | An install, `restart_with_build`, `push_app`, `pull_app` or `add_media` of this hold is still running. | Wait for its answer, then call again. |
| "The Mac did not open the channel. An operation of this hold may still be running on the device; …" | The last channel's operation did not end within 8 seconds, or the Mac did not answer. | Try again once that operation ended. |
| "The hub did not open the channel in time. Try again." | The hub took the connection and did not answer within 20 seconds. | Try again; check the hub if it stays. |
| "The folder could not be put in place …, and the folder it was to replace could not be put back …" | A `get` with `replace` failed at the last step and could not restore the old folder. | The old folder is in the place the message names, on your machine. Move it back. |
| "An operation of the last hold is still running on this device. It comes back when the operation ends." | The last holder's operation did not stop when the hold ended. | Wait; the device comes back by itself. |
| "An operation of the last hold may still be running on this device. …" | An install or an import into the photos was cancelled, or Tether ended while an operation ran. | Wait a few minutes, or have the device shut down. |
| "An operation of the last hold did not end in time and may still be running on this device. …" | An install or an import into the photos met its time limit. | Have the device shut down. |
| "Tether could not make sure that the ports of the last hold on this device are closed. …" | The device did not confirm it. | Wait a minute, then have the device shut down. |
| "Tether could not delete the files of the last hold on this device. …" | The Mac could not clean up, after several tries. | Restart Tether on that Mac to try again. If it stays, its owner deletes `Fleet/Lease Files` while Tether is not running. |

## What this does not isolate

Apps in every simulator on a Mac run as the same macOS user as Tether. An app that an earlier or
an adjacent job installed could read files of that user, these included, while they exist. Other
clients cannot reach them through the hub or Tether. For a clean Mac account per job, use
[single-use workers](fleet-disposable-workers.md#disposable-workers).

A port rule is a private way to one device. It is not a public address, and a hub has none for it.
What it does not protect:

- **The agent's machine.** While a `forward` rule is open, its port on `localhost` is open to every
  program and every user of that machine, as with any server on `localhost`. Tether cannot tell them
  apart. A web page open in a browser there can also send requests to it. Do not open one on a
  machine you share with people who may not use the device.
- **The server behind a `reverse` rule.** Every app on the held device can reach it, not only the
  one under test. Reverse a port only to a server meant for that. The same holds for a host of
  `--allow-hosts`, which sees the agent's machine as the one that asks: list single hosts with their
  port, and a wildcard only for a domain whose every host may be reached.
- **The network of the agent's machine, with egress on.** Every app on the emulator, and every web
  page in it, reaches what `--allow-hosts` names, and without that list every host this machine
  reaches. Give the list whenever the machine is in a network the app under test has no business in.
- **What an app can reach anyway.** An app in a simulator can connect to anything that listens on
  the Mac's own `localhost`, and an app in an emulator that a person started reaches the same at
  `10.0.2.2`, the adb ports of the Mac's other emulators included. Rules neither open nor close
  this, and the [offline filter](simulator-network.md) lets loopback traffic through. Keep nothing
  on that Mac's `localhost` that a leased app must not reach. From a disposable emulator only ports
  53 and 8081 can be reached there; see
  [What a leased app can reach](fleet-configuration.md#what-a-leased-app-can-reach).
- **adb on an emulator that asks for no key.** An emulator image can let in anyone who reaches its
  adb daemon. A rule does not lead there, but an app the agent installed can listen on a port of its
  own and pass the connection on to the daemon. On such an emulator, allowing `ports` is no boundary
  against adb and the shell it gives on that device. A disposable emulator's daemon is closed to the
  apps on it.

adb gives more, and these are for the owner of the machine that runs the emulator to weigh before
`--fleet-agent-adb`:

- **The network.** On a Mac the emulator reaches what that Mac reaches, except the Mac itself. Keep it
  out of networks the agents must not see. On Linux an emulator with adb has no network.
- **Two ports of the Mac.** The emulator reaches ports 8081 (Metro) and 53 (a name server) of the Mac
  ([why](fleet-configuration.md#what-a-leased-app-can-reach)). Run nothing private there.
- **The disk.** A file that `push`, `install` or `sync` would write is refused while the Mac has less
  free space than its `free-disk`. A shell is not stopped: what it writes grows the emulator's own
  disk image, up to the size that image has, until the emulator is deleted.
- **The agent's machine.** While the hold lasts, every program and user there can use the adb server
  on its port, as with any adb server. Do not open one on a machine you share with people who may
  not use the device.
