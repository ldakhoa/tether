# The lease channel

A hold of a device has one connection for its tools. [Files and port
rules](fleet-files-and-ports.md), and [commands in an
emulator](fleet-device-control.md#run-a-command-in-an-emulator), travel on a second connection, the
lease channel. The `tether-fleet` command and the MCP server open it for you. This page is for a
program that opens it itself, on top of [the device protocol](fleet-device-protocol.md).

[`examples/lease-channel.mjs`](examples/lease-channel.mjs) is a complete client in Node.js 18 or
later, without packages: it claims a device, opens the channel, opens a port rule and sends bytes
through it.

```sh
export TETHER_HUB_URL=https://fleet.example.com
read -rs TETHER_HUB_API_TOKEN && export TETHER_HUB_API_TOKEN   # a device token
node docs/examples/lease-channel.mjs SESSION_ID 8081 "hello"
```

## Open it

1. Claim the device with [`GET /api/v1/devices/:sessionId`](fleet-api.md#get-apiv1devicessessionid)
   and wait for `{"status":"ready"}`.
2. On that connection send `{"tool":"lease_channel","arguments":{}}`, framed as every request is.
   The reply is `done` with a JSON document as its `text`:
   `{"key":"…","allow":["files","ports"]}`. A `failed` reply says why there is no channel. A held
   [lab phone](fleet-lab-phones.md) has none.
3. Open a WebSocket at `GET /api/v1/lease/channel` with `Authorization: Bearer` and the same token,
   and the key in the `tether-lease-key` header. Send no cookie and no `origin` header. Never put
   the key in the address.

`allow` says what this hold may do: `files`, `ports`, `commands`, `egress` and `adb`. Ignore a word
you do not know. The device's row may also list `screen`, which is
[a WebSocket of its own](fleet-api.md#the-messages-of-a-screen-socket), and a pool can allow
`baselines`, which is [a request on the hold](fleet-device-protocol.md). Neither is ever in this
`allow`.

The grant may also include `"metro":true` when the host and pool permit private reverse port
8081 on this device. The explicit Metro check needs both that flag and `ports` before the
client contacts its own listener. An absent flag leaves the check unavailable. The existing
manual port rules still follow `allow` and the host and pool port lists.

| Status | When |
| --- | --- |
| 101 | The channel is open. |
| 400 | Not a WebSocket request, or no `tether-lease-key`. |
| 403 | The key is unknown, used or another token's, or its hold has ended. |
| 504 | The Mac did not open its end. An operation of this hold may still run on the device. |

A key works once, and a hold has one channel at a time. After a channel was lost, ask for a new key.
Closing the claim's connection ends the channel, the rules and the files.

## The bytes of the WebSocket

The WebSocket carries one byte stream each way, the same as the claim's connection:

- Send binary messages of at most 65,536 bytes each. Where one message ends means nothing: read the
  stream, not the messages.
- An empty binary message ends your direction, and one from the hub ends the other. A close frame
  ends both.
- Send no text message. The hub ends the channel at one.
- Answer a WebSocket ping with a pong, and mask your frames, as every WebSocket client does.

## Streams

Inside the byte stream both ends speak
[yamux](https://github.com/hashicorp/yamux/blob/master/spec.md). A frame has a header of 12 bytes,
every number big-endian:

| Bytes | Field | Values |
| --- | --- | --- |
| 1 | version | 0 |
| 1 | type | 0 data, 1 window update, 2 ping, 3 go away |
| 2 | flags | 1 SYN, 2 ACK, 4 FIN, 8 RST |
| 4 | stream ID | 0 for the ping and go-away of the whole channel |
| 4 | length | data: the bytes that follow. Window update: the bytes granted. Ping: a value to echo. Go away: a reason, 0 for a normal end. |

- You open a stream for each request, with an odd ID that only grows: 1, 3, 5. The first frame of a
  stream carries SYN. The Mac opens streams with even IDs, only for a [reversed port](#port-rules).
- Each side of a stream starts with a window of 262,144 bytes. A data frame takes from the sender's
  window, and a window update adds to it. Never send more than you were granted: the Mac ends the
  channel. Grant what you have read with a window update, at the latest when half the window is
  used.
- FIN ends one direction of a stream. RST ends the stream: read what arrived before it.
- Answer a ping that has no ACK with a ping that has ACK and the same value. A go away ends the
  channel.

Keep your side of a stream open until you have read what you asked for, then end it with FIN.

## A request and its answer

Each stream you open starts with one request: a big-endian `u32` length and that many bytes of
JSON. The Mac answers the same way:

```json
{"code":"ok","message":"Done.","kind":"file","size":5}
```

`code` is one of [the codes](#codes) and `message` a sentence for a person. `kind`, `size`,
`entries`, `used` and `adb` appear where the table below says so. Ignore a field you do not know. A request
with an unknown field, or without one it needs, is answered `invalid_request`. A request must arrive
within 30 seconds of opening the stream.

| `op` | Fields | What happens |
| --- | --- | --- |
| `put` | `name`, `kind`, `size`, `replace` | The answer is `ready`; send the [data](#data), then read a second answer: `ok` with `kind` and `size`. `kind` is `file` or `folder`, and a folder travels as a tar stream of `size` bytes. |
| `get` | `name`, `offset`, `length` | `ok` with `kind` and, for a file, `size`, then the data. `offset` and `length` ask for part of a file; a folder comes whole, as a tar stream. |
| `list` | | `ok` with `entries` (each `name`, `kind`, `size`) and `used`, the bytes they take. |
| `delete` | `name` | `ok`. |
| `push_app` | `name`, `app`, `path` | Copy the file entry `name` to `path` in the data folder of app `app`. |
| `pull_app` | `app`, `path`, `name`, `replace` | Copy a file of the app's data folder to the entry `name`: `ok` with `size`. |
| `add_media` | `name` | Add a photo or video entry to the device's library. |
| `install` | `name` | Install a `.app` folder or `.apk` entry. |
| `reverse` | `port` | A [port rule](#port-rules). |
| `egress` | `port` | A [port rule](#port-rules) that also takes the emulator's web traffic. |
| `forward` | `port` | A [port rule](#port-rules). |
| `connect` | `port` | One connection through a `forward` rule. |
| `run` | `words`, `input`, `seconds` | A [command in an emulator](#commands). |
| `adb` | `service` | Open one [service of the emulator's adb](#adb): raw bytes go both ways after `ok`. |
| `adb_device` | | `ok` with `adb`: what the emulator's adb daemon says about itself. |

`push_app`, `pull_app`, `add_media` and `install` act on the device, and may wait for a person at
the Mac. Until they end the Mac answers `working` every 10 seconds, then the final answer. A client
gives up after 30 minutes, and then cannot know the outcome. A second one while one runs is answered
`busy`.

An entry's name has 1 to 128 ASCII letters, digits, spaces and `. _ + @ -`, and does not start with
`.` or `-`. A folder holds only files, folders and relative links that stay inside it.

## Data

The data of a `put`, `get` and a command's input travels in chunks: a big-endian `u32` length, at
most 65,536, and that many bytes. A length of 0 ends the data, followed by the 32 bytes of the
SHA-256 of all of it. Take nothing for complete until the digest matched. Data that stops for 30
seconds ends the transfer with `stalled`.

## Port rules

`reverse` and `forward` name a port on the device, from 1024 up. The rule lasts as long as its
stream: the Mac answers `ok` once the rule stands, and you hold the stream open. End your side to
remove the rule, and the Mac answers `ok` once it is gone, or `rule_ended` when the device ended it
first. Anything you send on the stream ends the rule too.

- **`forward`:** for each connection open a stream and send `connect` with the same port. After
  `ok`, raw bytes go both ways, and ending one direction ends it on the device. Without a rule the
  answer is `no_rule`.
- **`reverse`:** each connection an app of the device makes to `localhost:port` arrives as a stream
  that the Mac opens. It starts with `{"port":8081}`, framed like a request, and needs no answer:
  raw bytes follow. Reset a stream you cannot serve.
- **`egress`:** a `reverse` rule with the emulator's system proxy set to its port for as long as the
  rule stands. What arrives speaks HTTP to a proxy, which your program has to be: `CONNECT` for
  HTTPS, and whole addresses in the requests of plain HTTP. It is for disposable Android emulators.

A hold has at most 8 rules and 64 connections. The Mac's owner and its pool can name the only ports
rules may use, and another port is answered `port_not_allowed` with a message that names them.

## Commands

`run` takes a program and its arguments as `words`, the number of bytes it reads as `input`, and the
longest it may run as `seconds`, from 1 to 600. With `input` above 0 the Mac answers `ready`, and
you send that many bytes as [data](#data), at most 8 MiB. While a person is asked the Mac answers
`working`, and `ok` once the command runs. Frames follow: one byte for the kind, a big-endian `u32`
length and that many bytes, at most 65,536.

| Kind | Frame | Bytes |
| --- | --- | --- |
| 0 | alive | none: the command runs and says nothing |
| 1 | output | what the command printed |
| 2 | error output | what it printed as an error |
| 3 | ended | JSON: `code`, `message` and, for a command that ended by itself, `status` |

A stream that ends without an `ended` frame was cut off, and how the command ended is unknown.
Ending your side of the stream ends the command.

## adb

`adb` opens one service of the held emulator's adb daemon, by the name adb gives it, such as
`shell,v2,raw:getprop` or `sync:`. After `ok` the stream carries the bytes of that service as adb
defines them, both ways. adb has no half close, so ending your side ends the service.

These names pass: `shell` with its options, `exec`, `sync`, `abb`, `abb_exec`, `jdwp`, `track-jdwp`,
the local sockets of the device (`localabstract` and the like), and `tcp:` with a port alone, which
needs `ports` in `allow` and follows the [rules for ports](#port-rules). Any other is answered
`adb_service`. `sync`, `abb` and `abb_exec` are answered `insufficient_disk` while the Mac is short
of disk space.

`adb_device` answers with `{"product":"…","model":"…","device":"…","features":["shell_v2"]}` as
`adb`, where `features` has only what a client may use here. A client that puts an adb server of its
own in front of this, as `tether-fleet device adb` does, needs it for `adb devices -l` and
`adb features`.

## Codes

| Code | When |
| --- | --- |
| `ok` | Done. |
| `ready` | Send the data. |
| `working` | The operation is still running; read the next answer. |
| `invalid_request` | The request or a field is wrong, or a port below 1024. |
| `invalid_name` | Not a name an entry can have. |
| `not_found` | No entry has this name. |
| `exists` | An entry has this name and `replace` is false. |
| `busy` | Another transfer uses the entry, another operation runs on the device, or the channel carries as much as it takes. |
| `too_large` | The entry is larger than 2 GiB. |
| `lease_full` | The hold's files would take more than 4 GiB. |
| `too_many_entries` | The hold has 200 entries already. |
| `too_many_members` | A folder holds more than 20,000 files, folders and links. |
| `volume_full` | The Mac keeps its free space to start devices. |
| `stalled` | No data arrived for 30 seconds. |
| `checksum_mismatch` | The data did not match its digest. |
| `bad_archive` | The tar stream holds something that is not unpacked. |
| `not_allowed` | `allow` does not include what the request needs. |
| `unsupported` | This device cannot do that. |
| `needs_approval` | Nobody at the Mac could approve it. |
| `declined` | The person declined, or the hold ended. |
| `device_failed` | The device could not do it. |
| `no_app_file` | The app has no file at that path. |
| `not_a_file` | A file was needed and the entry is a folder. |
| `not_a_folder` | A folder was needed and a file is in the way. |
| `unknown_app` | The app is not installed. |
| `sandbox_media` | Media import is unavailable in the simulator sandbox. The file stays in the lease and the copy does not count against its limit. |
| `device_limit` | More than the device takes: 64 MiB for a file of an Android emulator, 512 MiB for an app. |
| `copy_limit` | The hold has copied 8 GiB to its device. |
| `port_in_use` | Something else has the port. |
| `adb_port` | The port is the emulator's adb. |
| `adb_service` | `adb` named a service that does not pass. |
| `rule_exists` | The hold has this rule already. |
| `too_many_rules` | The hold has 8 rules already. |
| `no_rule` | No `forward` rule names this port. |
| `port_not_allowed` | A list of the Mac or its pool leaves this port out. |
| `nothing_listening` | Nothing on the device listens on the port. |
| `rule_ended` | The device ended the rule, as when it restarts. |
| `proxy_in_use` | The emulator has a proxy set already, which `egress` would replace. |
| `proxy_left` | The emulator did not confirm that its proxy setting is gone. Turn `egress` on and off again, or end the hold. |
| `no_terminal` | `run` without words: no terminal is offered. |
| `input_too_large` | The input of a command is above 8 MiB. |
| `command_timed_out` | The command met its time limit. |
| `command_lost` | The emulator did not say how the command ended. |
| `only_disposable` | The emulator stays after the hold, so it takes no commands. |
| `insufficient_disk` | The Mac has less free disk space than its owner keeps. |
| `command_unsure` | The command was cut off and may still run. |
| `ended` | The hold ended. |
| `internal` | The Mac could not do it. Try again. |

A newer Mac may answer a code that is not here. Treat it as a refusal and show its `message`.

## Versions

A channel needs a hub and a Mac that have it.

- A hub that does not know the request passes `lease_channel` to the Mac, which answers `failed` and
  says to update the hub.
- A Mac says what it offers when it connects: `lease_files_v1`, `lease_ports_v1`, `lease_adb_v1`,
  `lease_commands_v1` and `lease_egress_v1`. The device's row then lists `files`, `ports`, `adb`,
  `commands` and `egress`, and the reply to `lease_channel` allows what this hold has. A hold with nothing to allow is answered
  `failed` with the reason.
- A Mac says `lease_port_list_v1` when it keeps to a pool's list of ports. A pool with such a list
  gives `ports` only to a hold of such a Mac.
- `lease_metro_v1` alongside `lease_ports_v1` says the host permits a reverse rule for port 8081.
  The hub checks the pool too. A runner must still obtain a private grant, check its local Metro
  and ask the host to open the rule. An older host without this signal can still offer ordinary port rules.
- New requests, codes and words of `allow` are added. An older Mac answers a request it does not
  know with `invalid_request`.

## Limits

| Limit | Value |
| --- | --- |
| Message of the WebSocket | 64 KiB |
| Window of one stream at the start | 256 KiB |
| Streams of the channel at once | 392 |
| File transfers at once | 128 |
| Connections of all port rules | 64 |
| Port rules of a hold | 8 |
| adb services at once | 32 |
| Name of an adb service | 16 KiB |
| Lowest device port | 1024 |
| Request or answer | 64 KiB |
| Data chunk | 64 KiB |
| Silence that ends a transfer | 30 seconds |
| `working` answers | every 10 seconds |
| Longest wait for a device operation | 30 minutes |
| One entry | 2 GiB |
| All entries of a hold | 4 GiB |
| Entries of a hold | 200 |
| Members of one folder | 20,000 |
| Copied to the device in one hold | 8 GiB |
| Installed `.apk` | 512 MiB |
| Command words | 512 |
| Bytes of all command words | 32 KiB |
| Input of a command | 8 MiB |
| Longest command | 600 seconds |

One stream past 392 ends the whole channel. The other limits refuse one request.
