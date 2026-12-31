# Your own rule for who gets a device

A hub shares devices out by arrival, and by account when several people wait. If your team needs
another rule, such as "release builds first" or "no nightly jobs during the day", write it as a
small program. The hub runs it for each new claim, and it can let the claim go on, move it forward
or back in the queue, or refuse it with a sentence.

Without a program nothing changes. For a plain limit you need no program: see
[Two limits without a program](#two-limits-without-a-program).

## Set the program

Put the program on the hub's computer, in a folder that only root or the hub's user can change,
then name it by its absolute path:

```sh
tether-hub config set admission-command /etc/tether/admission
tether-hub config set admission-timeout 5s
```

To give it fixed arguments, write a JSON list. Nothing is ever given to a shell:

```sh
tether-hub config set admission-command '["/etc/tether/admission", "--strict"]'
```

A running hub follows the change within a few seconds; `off` turns it off. A run that is going on
finishes with the program and time limit it started with. The program can be named only in the
hub's settings file and on its command line (`--admission-command`): there is no variable, and no
request to the hub can read or change it.

The program and its folder, the folders above it, and any argument that is the path of a file must
belong to root or to the user the hub runs as, and nobody else may be able to write to them. The
hub checks this at start, when the setting changes and before each run. At start it refuses to
run; later it refuses the claims until the file is put right.

## What the program reads

One line of JSON on standard input:

```json
{
  "version": 1,
  "request": "1790000000-9b2f6a4e-1c3d-4e5f-8a9b-0c1d2e3f4a5b",
  "kind": "booking",
  "token": {"id": "BBBBBBBBBBBBBBBBBBBBBB", "label": "CI"},
  "member": "m_0123456789",
  "run": "1790000000-1c3d6a4e-9b2f-4e5f-8a9b-0c1d2e3f4a5b",
  "requirements": {"sessionId": "…", "revision": "…", "leaseSeconds": 300, "waitSeconds": 60},
  "candidates": [
    {"session": "…", "mac": "Studio Mac", "platform": "iOS", "model": "iPhone 17", "tags": []}
  ],
  "device": "…",
  "waiting": 2,
  "holding": {"token": 1, "member": 3},
  "metadata": {"job": "nightly"}
}
```

| Field | What it is |
| --- | --- |
| `version` | `1`. A later version may add fields; ignore those you do not know. |
| `request` | The ID of the booking, or one the hub made up for a direct connection. |
| `kind` | `booking`, `connect` (one device, at once or queued), `any` (whichever of several is free first) or `flow` (a flow run holding its own device). |
| `token` | The ID and name of the device control token. A name that holds an `@` is `null`, as it may be an email address. |
| `member` | The ID of the token's owner. Absent when the token has none. |
| `run` | The run the booking belongs to, if it names one. |
| `requirements` | What was asked, as it was asked: `sessionId` with `revision`, `candidates` or `match`, and `serviceTier` and `require` when a booking has them. A booking's label is left out. A direct claim has `sessions` and `waitSeconds`. |
| `candidates` | The devices that would do, at most 16. |
| `device` | The `session` of the device the claim gets if you agree. `null` while the hub still chooses ([below](#when-the-hub-chooses-the-device)). |
| `waiting` | How many requests wait for those devices now. |
| `holding` | How many devices this token, and this account over all its tokens, hold now. |
| `metadata` | What the client added with `--meta` ([below](#tell-the-program-more)); `{}` without any. |

It holds no token, address, email address, screen or app content.

The program runs as the hub's user, in the folder `/`, in a process group of its own. Of the hub's
environment it gets `PATH` and `HOME`, plus `TETHER_ADMISSION=1`. It inherits no file or socket
that the hub has open.

## What the program answers

Exit with status 0 and write one JSON object of at most 64 KiB to standard output:

| Answer | What happens |
| --- | --- |
| `{}` | The claim goes on as without a program. |
| `{"priority": 200}` | The claim goes on with this priority: a whole number from -1000 to 1000. `{}` is the same as 0. |
| `{"deny": "Nightly jobs start at 20:00."}` | The claim is refused, and the client shows this sentence. 1 to 500 characters; control characters are removed. |

Fields the hub does not know are ignored. A known field of the wrong type is a failure.

The hub first makes its own checks (the token, its [device pools](fleet-device-control.md#restrict-device-control-by-pool)
and the limits), so the program hears only of claims the hub would take. After the answer it checks
everything again, since the device, its tags, the token or a limit may have changed. The program can
never let in what the hub refuses.

A booking that names its device is decided once. Sending the same booking again, during the run or after it, gives the
decision that was made, for up to an hour. Refusals are remembered in memory, so after a restart of
the hub the program is asked again. Renewing, attaching, releasing and reading are never decided on.
A flow run that found no free device and tries again makes a new claim each time.

### When the hub chooses the device

A booking can say [what it needs](fleet-api.md#post-apiv1bookingsid) instead of naming a device.
Your program then hears of it twice, with the same `request`:

1. When it is made. `device` is `null` and `candidates` lists what fits now, which is nothing when
   the booking waits for a Mac to come back. This answer sets the priority.
2. When it is about to get a device. `device` and the one entry of `candidates` are that device. A
   priority in this answer is ignored. If you refuse, the booking does not get this device and
   goes on waiting for another one that fits. The client is not told your sentence. A booking that
   does not wait tries the next free device, and ends with the code `admission_refused` when none
   is left. If the program fails here, the booking ends with `admission_unavailable`.

A rule about people, jobs or times can answer the first question and let the second through. A rule
about a Mac or a device has to look at `device`. In the second question the booking itself is not
yet part of `holding`.

The devices people open in the browser are not decided on: there the Mac hands out the device, not
the hub. See [One person per device](fleet-sessions.md#one-person-per-device).

## When the program fails

The client gets HTTP 503 with the code `admission_unavailable` and may try again. It is never told why.
You are: the event `admission.failed` carries one of these reasons, and `tether-hub logs` also shows
the end (2 KiB) of what the program last wrote to standard error while the hub runs.

```sh
tether-hub logs --event admission.failed
```

| Reason | What happened |
| --- | --- |
| `not-trusted` | The program is missing, or someone other than root and the hub's user can change it. |
| `not-started` | It could not be started, for example because its interpreter is missing. |
| `exit-status` | It ended with a status other than 0. |
| `signal` | A signal ended it. |
| `timed-out` | It took longer than `admission-timeout`: 5 seconds unless set, 1 to 60. |
| `output-too-large` | It wrote more than 64 KiB. |
| `invalid-answer` | It did not write one JSON object with the fields above. |
| `busy` | Eight programs ran and 64 claims waited for a turn, the account already had eight claims being decided, or a claim waited 30 seconds for its turn. The client gets the code `hub_busy`. |

A failure is not remembered: the same booking can be sent again. When the time is up the hub sends
the whole process group the end signal, and kills it half a second later. A client that goes away
and a hub that stops end the program too. Whatever the program starts and leaves in its process
group ends with it.

At most four programs run at once for one account, a member with all their tokens or a token of its
own, so one that claims many devices leaves turns for the others. An account that starts more than
eight claims at the same moment should send the refused ones again.

A slow program delays only the claims that wait for it. Devices that are held go on, and can be
renewed and released.

## The order of the queue

The request with the highest priority is served first. Requests of the same priority keep the hub's
usual order: accounts take turns, then the earlier request goes first.

A waiting request gains 100 for each full minute, so that one with a low priority is not passed
forever. One that started at -200 is level with a new one of 0 after two minutes. Among requests of
the same priority this changes nothing.

A priority never takes a device from whoever holds it and never passes a limit of a pool, an account
or a Mac. A request held back by an account or platform limit lets the others past, whatever
its priority. Its booking receipt shows `account_full` when that limit is the first blocker
and `queuePosition` while it has a place in line.

`tether-fleet bookings list` and each booking's receipt show the priority it was given, and
`tether-fleet devices list --json` shows for each device how many requests wait and the highest
priority among them, as `queue`. The event `booking.queued` has it as `priority=<n>`.

### Limit an account by platform

For example, allow each account up to three devices, including at most one iPhone or iPad
and at most two Android devices.

```sh
tether-hub config set devices-per-account 3
tether-hub config set ios-devices-per-account 1
tether-hub config set android-devices-per-account 2
```

Each setting defaults to `off` and works independently. The hub counts all the account's
device tokens across Macs. It uses the authenticated account and the device's reported platform.
Changing a label or job metadata gives no extra capacity. Creating a device, attaching and
cleaning up each count as part of one hold. Lowering a limit leaves existing holds alone.

If a connection ends during cleanup, the device still counts while the same Mac
lists the original session ID on that device. When the session disappears, a
request waiting on another Mac can proceed. Disposable workers report a fresh
session ID for each hold. The ID gives no access to the device. If an older
host omits the ID, the hub cannot attribute the session to an account after
the connection ends. The host still reports that device as busy.

A request for a specific iPhone waits for that iPhone when the account has reached its iOS
limit. A request that also names an eligible Android device can take that device instead.
The [token reply](fleet-api.md#get-apiv1token) shows the three limits. The account slots
in `GET /api/v1/status` describe the overall limit, so a platform can be full even when
the account has slots left.

## Tell the program more

A client can add up to 16 pairs for your program:

```sh
tether-fleet bookings create "$request" --session "$session" --revision "$revision" --meta job=nightly --meta branch=main
tether-fleet device connect phone --platform ios --meta job=release
tether-fleet flow run flows/*.yaml --meta job=nightly
```

Agents pass the same as `metadata` to `connect_device`, and [scripts](fleet-api.md#post-apiv1bookingsid)
in the body of a booking. A key has 1 to 64 characters from `a-z`, `0-9`, `_`, `.` and `-`; a value
has at most 256 characters.

The pairs go to the program and nowhere else: the hub does not store, list or log them. Anyone who
holds a token can write anything there, so treat them as a request, not as proof. Decide who
someone is by `token` and `member`.

A hub without a program accepts the pairs, ignores them and says so. A hub from before this feature
refuses a booking that carries them. For a direct connection they travel in a header of up to
56 KiB; raise the header limit of a [reverse proxy](fleet-proxy.md) if you send long ones.

## Two examples

Release jobs first, nightly jobs last and never during working hours:

```python
#!/usr/bin/env python3
import json, sys, time

request = json.load(sys.stdin)
job = request["metadata"].get("job")
if job == "release":
    print(json.dumps({"priority": 300}))
elif job == "nightly" and 9 <= time.localtime().tm_hour < 18:
    print(json.dumps({"deny": "Nightly jobs run between 18:00 and 09:00."}))
elif job == "nightly":
    print(json.dumps({"priority": -300}))
else:
    print("{}")
```

Trial tokens get one device at a time, and an account that already holds three stands behind the
others:

```python
#!/usr/bin/env python3
import json, sys

request = json.load(sys.stdin)
label = request["token"]["label"] or ""
if label.startswith("Trial") and request["holding"]["token"] >= 1:
    print(json.dumps({"deny": "A trial token holds one device at a time."}))
elif request["holding"]["member"] >= 3:
    print(json.dumps({"priority": -100}))
else:
    print("{}")
```

`holding` is what was held when the program started. Two claims at the same moment both see the old
number, so use `max_held` below when a limit must be exact.

## Try it by hand

To prepare an example in the dashboard, open **Settings → Hub → Status → Hub logs and
local checks → Try an admission rule**. Pick a job, change the queue and hold counts,
and choose **Download sample**. The name reflects your choices, for example
`admission-nightly-ci-2-1-3.json`. The file uses fictional IDs and stays on your computer.
If the hub is on another computer, copy the file there. Run the command shown on the page
from the folder containing that file.

You can also save your own example as `request.json` and run the command below. Either way,
the configured program runs once as the current user and books nothing. The hub can be stopped.

```sh
tether-hub admission test --request request.json
```

It prints `Admitted with priority 300.` or `Refused: ` and the sentence, after whatever the program
wrote to standard error. A failure is an error that names the reason.

## Two limits without a program

**`max_held`: how many devices one token may have.** In [`device-pools.json`](fleet-device-control.md#restrict-device-control-by-pool),
write a token as an object:

```json
[
  {"mac":"AAAAAAAAAAAAAAAAAAAAAA","mode":"shared","tokens":[{"id":"BBBBBBBBBBBBBBBBBBBBBB","max_held":2}]},
  {"mac":"CCCCCCCCCCCCCCCCCCCCCC","mode":"shared","tokens":["BBBBBBBBBBBBBBBBBBBBBB"]}
]
```

The number, 1 to 512, counts what the token holds and what it waits for, over all Macs. If several
rows give one, the smallest counts. One claim more is answered with HTTP 429, the code
`holder_limit` and the list of what the token has. Two claims at the same moment cannot both take
the last place. The hub reads the file when it starts.

**`agents-only-macs`: keep agents off the Macs people use.**

```sh
tether-hub config set agents-only-macs on
```

The hub then sends agents and CI only to Macs that report they serve agents alone
([`--fleet-agents-only`](fleet-device-control.md#control-a-virtual-device-from-an-agent)). The other
devices are listed apart with the reason `mac_not_for_agents`, and a claim for one is refused. What
is held goes on until it is released.

The other direction is the Mac's own choice. The hub cannot make a Mac refuse the person who sits at
it, or agents that run on it: start the Mac with `--fleet-agents-only` for that.
