# Videos on flow reports

A runner can attach one video to each flow in a [fleet report](fleet-runs.md#play-a-flow-video).
This is separate from live viewing and recordings attached to a build. Recording is off by
default.

**Treat the entire clip, including the metadata, as visible to the team.** All signed-in
members, including Viewers, and API tokens with view access can read it. Do not upload real
accounts, notifications, credentials, private input or flows using secrets. The hub does not
edit the recording or remove audio. The dashboard plays it muted.

## Record a device over MCP

To keep video on the computer running your MCP server rather than attach it to a team
report, use a [device control token and an opted-in Mac](fleet-device-control.md#control-a-virtual-device-from-an-agent).
Run `tether-fleet mcp --hub https://fleet.example.com --allow-devices --allow-recordings`
or `tether mcp fleet https://fleet.example.com --allow-devices --allow-recordings`.
Recording is off by default. The hub relays the bytes but doesn't save a report or a clip.
The file and path may be accessible to the agent. Use only synthetic data, with permission
to record everything on screen, including notifications.

1. `connect_device` to a free virtual device, then `boot_device` if necessary.
2. Call `start_recording` with just its `sessionId`. Wait for `recording: true` before
   acting. No frame yet? Wait for the screen to appear before trying again.
3. Use device tools or `run_flow`. Do not mix video with `capture: true` flow capture.
4. Call `stop_recording` with the same `sessionId` before shutting down or disconnecting.
   Wait for `path`, `bytes` and `limited`. The Mac may stop early near 100 MiB (`limited: true`).
   The silent MP4 is in the MCP server's temporary directory, not on the device host.
   Copy it somewhere safe if needed and delete it when done. Exiting the MCP server doesn't
   remove completed files, but the operating system can clean up temporary storage.
5. Call `disconnect_device`. Disconnecting before stopping discards the recording. A failed
   transfer can close the device connection; check the hold before continuing.

The server accepts no output path. It reserves room in its recording allowance for a full
100 MiB clip before starting, with limits of 500 MiB and 100 saved files per server process.
These limits don't check available disk space. Video does not grant screenshot or live sharing tools.

## Record a fleet flow

Use a device control token in `TETHER_HUB_API_TOKEN` and a separate build-write token in
`TETHER_HUB_RUN_TOKEN`. After [connecting the Fleet CLI](fleet-cli.md), run:

```sh
tether-fleet flow run smoke.yml --device 'Test Pixel' --share-video
```

The same flag works with `tether flow run --hub <origin>`. It requires fleet reporting, not
`--no-record` or a local MCP run with `--record-hub`. A secret step in **any** input file,
even one skipped by a filter, disables video for the whole run. `--share-live` does not save a
movie, and `--share-video` does not start a live view. You can ask for both.

The Mac records the held simulator or emulator screen as a silent H.264 MP4, up to 24 fps.
It starts after device preparation and installation, and stops at the end of each executed
flow, including failures. The clip can include notifications, previous app state and anything
typed on screen. Timing metadata contains step offsets and touch coordinates, not step
arguments. The offsets are approximate; long flows can run out of room for markers.

The Mac uses a private temporary directory and stops capture if the session closes or the
hold ends. The CLI sends the flow result before fetching the finished clip, then queues the
hub upload in the background. Retrieving a large clip from the Mac can delay the next flow
on that device. The host stops early near the 100 MiB limit. If the Mac cannot record or an
upload fails, the CLI warns once and keeps the test result. After sending the final report,
the CLI gives queued uploads the rest of its ten-second finish window. Cancellation can drop
unfinished clips. To replay a shared clip, open **Runs → Play Video** on the hub.

### External suites

With [`tether-fleet run`](fleet-cli.md#run-an-external-test-suite-on-a-fleet-device),
`--share-video` captures one silent video for the entire command. Open **Play suite video**
above the flows. Filtering the list leaves this button available. The first failed test owns
the recording for storage and retention. If there are no failures, the first passed test owns
it. No clip is uploaded when all cases were skipped.

## Review a failure

Choose **View in video** on a failed step to open the recording paused at that step.
You can also press **J** or **K** on the run to focus a failure, then **Enter** to see it.
The play icon on other steps opens their frames. **Play Video** plays from the beginning.

Use **Previous** and **Next** or **J** and **K** inside the player to move between steps.
Single-key shortcuts respect the dashboard setting and leave the slider and menus alone.
Press **Esc** to return to the report. The browser fetches the video only when you open it.
It keeps the last clip in memory, so opening it again from the same run does not download it a
second time. Each open still asks the hub first, and the clip is dropped when you leave the run or
the page, sign out or change accounts, or when the hub no longer offers that same video.

For a flow with retries, the report lists the first attempt's steps. Select the play icon
beside an attempt to inspect its start. The step menu includes later attempts when the
runner saved their timestamps. Steps beyond the first failure may have only a number.
If a requested marker is missing, past the end or in a gap, the player stays paused at
the beginning and explains why.

## Send a clip

Use the run's original build-write token. For a run created in the browser, use the creator's
session or one of their build-write tokens. Send requests over HTTPS to the same trusted hub.
Set the base path to `/api/v1/runs/<run-id>/flows/<index>/video`, using the flow's zero-based
index from the report. Send JSON with `Content-Type: application/json` except for the chunks.

1. `POST <base>/open` with `{"formatVersion":1}` and any timing information. The hub returns
   `201` and `nextSeq: 0`. Reopening before the clip ends returns `200` and the next sequence
   number without changing the original metadata.
2. `POST <base>/chunks/0`, then `/chunks/1`, and so on. Send 1 byte to 8 MiB of the original
   file per request, not base64 or a multipart form. Set `X-Start-Ms` to the first timestamp in
   that chunk, in whole milliseconds from the start of the video. The Fleet CLI sends byte
   slices of one MP4 with `X-Start-Ms: 0` because they are not individually timed segments.
   Add `X-Keyframe: 1` only
   if decoding can start there. Use sequence numbers 0 through 10000. The response returns
   `nextSeq`. A retry below `nextSeq` returns `duplicate: true` without writing any bytes.
   Send in order: once a number is skipped, it cannot be filled later.
3. `POST <base>/end` with `{"lastSeq":0,"reason":"done"}` for a one-chunk video. Set
   `lastSeq` to the last sequence number sent, or `-1` if there were no chunks. Other reasons
   are `cancelled`, `size-limit`, `storage-full`, `runner-lost` and `truncated`. Repeating the
   request does not change the first ending.

Each JSON request is limited to 16 KiB. The hub concatenates chunk bytes without transcoding.
For dashboard playback, send a single browser-compatible MP4 beginning with an `ftyp` box
or a WebM file, not a series of independent clips or a raw codec stream. A missing chunk
can make the file unplayable. If capture returned only still images or never delivered a
keyframe, send `notRecorded: "jpeg"` or `notRecorded: "no-keyframe"` in the opening metadata
and end without chunks.

If your runner queues the upload, set `videoPending: true` in the flow result. This keeps
the report updating until the clip arrives, without creating an empty file. The video index
becomes available once the runner opens the clip.

The runner can finish uploading for 120 seconds after it finishes the report. After that,
an unclosed video is marked `truncated`. When the hub itself closes a lost run, an unfinished
video ends immediately with `runner-lost`. Further chunks for ended videos return `409`.

## Align playback with steps

Example opening metadata for two steps and a swipe:

```json
{
  "formatVersion": 1,
  "flowStartMs": 100,
  "stepStartsMs": [100, 2050],
  "gestures": [
    { "startMs": 2050, "durationMs": 600, "paths": [[0.5, 0.8, 0.5, 0.2]] }
  ]
}
```

Times are relative to the first frame. List `stepStartsMs` in execution order across all
attempts, including repeated steps. The player uses the step counts from the attempt history
to split these timestamps. For the first attempt it estimates missing starts from reported
durations and marks those times with **≈**. Retry markers stop at the first missing or
out-of-order retry timestamp. Each path is `[startX, startY, endX, endY]`, measured
from the top left in fractions of the video width and height. Use the same point twice for a
tap or hold, and two simultaneous paths for a pinch. A WebM without a declared duration can
include `durationMs` in the metadata.

`GET <base>/index` returns `meta`, `bytes`, `ended`, `endReason`, `evicted`, `chunks` and
`gaps` (missing sequence numbers). Each chunk lists `seq`, byte `offset`, `length`, `startMs`
and `keyframe`. `GET <base>` downloads the bytes, or returns `410` after eviction.
One `Range: bytes=…` is supported per request (`206` for a valid range, `416` otherwise).

## Manage storage

In **Settings → Defaults**, an Admin can set how many days to keep videos of passed flows
(0–365, default 3) and the shared limit in MiB (100–10,485,760, default 20,480). Zero days
removes passed videos at cleanup. Reducing a setting can remove clips immediately. The hub
never removes videos of active runs to make space.

The hub reserves the larger of 1 GiB and 10% of the volume. When a new chunk needs room,
the hub removes the oldest finished passed-flow videos first, then the oldest other finished
videos. Otherwise failed-flow videos last until their report is deleted. Removing a video does
not remove the steps, screenshot or outcome.

| Upload response | What to do |
| --- | --- |
| `413` · `chunk-too-large` | Split the chunk and resume at `nextSeq`. |
| `413` · `size-limit` | The video reached 100 MiB. Stop uploading it. |
| `507` · `storage-full` | The hub could not make room. The clip has ended. Check the disk reserve and team limit. |
| `503` | The hub, or this token's person, is at its [upload limit](fleet-builds.md#finding-and-testing-builds). With `Retry-After` and `X-Tether-Hub: busy`, the hub stored nothing: send the same chunk again after that many seconds. The `tether` command does so itself, up to five times. |

With a signed-in session, `GET /api/v1/settings` returns the team name, retention settings,
`video_usage_bytes` and `video_effective_cap_bytes`. An Admin can `PATCH` the same path
with `video_pass_retention_days`, `video_storage_cap_mb` or both, as JSON or form fields.
These settings endpoints do not accept API tokens.
