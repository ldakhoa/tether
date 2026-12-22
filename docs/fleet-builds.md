# Builds and reviews

Upload builds to the hub of a [fleet](fleet.md), test them on devices and review the results.

In **Builds**, choose **Upload Build** and drop one file into the dialog or browse for it.
Select the app and review status, or let the hub match the app by identifier. To override the
version or build number shown in the library, expand **Version and build number**. Choose
**Upload** to send the file.

To import a build from a link, choose **From URL**, paste a direct HTTPS download
link, and choose **Import**. The hub fetches the file without your browser’s cookies.
Use a public DNS name on port 443 and a link that works without signing in. A temporary
signed link is fine. The hub follows up to three HTTPS redirects. It applies the same
size limits and package checks as a file upload. **Stop waiting** leaves the import
unconfirmed. Check **Builds** before trying again.

An iOS download link ending in `.zip` or `.app` must return a ZIP with one simulator
`.app` at its root. If the link shows the contents of a folder, zip that folder first.
You can also link directly to a `.tar.gz`, `.tgz` or `.apk` file.

For iOS, put one simulator `.app` at the root of a
`.app.zip`, `.tar.gz` or `.tgz` archive. A device `.ipa` won't work. For Android choose an `.apk`,
not an app bundle. The hub checks paths, links, archive sizes and metadata. It packages the
simulator app for transfer to the Mac and preserves the original APK. These checks do not verify
a publisher's signature or make an untrusted app safe to run.

The hub finds an app by its identifier for that platform, or adds it. An app can have different
identifiers for iOS and Android. Choose **Manage App** to move a platform to another app, separate
it into its own app, rename an app or delete it. Comments, recordings and run results stay with
the build. **Deleting an app immediately deletes its builds and their associated material.**

## Who appears on a review

When an administrator removes someone, their builds, image comments and recordings
stay available under the usual access and retention rules. On the next load, the
build and recording omit the person's name and the comments say **Removed member**.
Renaming an active account updates its bylines. Rejoining with the same email or
name does not restore the old account's comment permissions. Removing an account
leaves the content intact, including any names in the files or comment text.

The hub uses account IDs for these bylines. After the schema 11 upgrade, earlier
builds and recordings have no displayed uploader because the old rows stored only
a name. Comments already have IDs. The migration preserves the older strings in
private storage. Protect backups and restore the database and roster together.
A snapshot taken before removal can restore the former member and their access.
Read [Back up and restore](fleet-operations.md#back-up-and-restore) before reconnecting.

## Finding and testing builds

Builds are grouped by version. On a wider screen, drag the right edge of **Apps** to resize
the column. Double-click the divider to reset it. You can also focus the divider and use the
arrow keys to resize or **Enter** to reset. The browser remembers the width. **Find an app**
appears for more than six apps. On a narrow screen, open the app menu.

Search by label or version and filter by review status. Editing
the version or build number only changes how the build is displayed. Clear it to restore the
file's value. A review marked **Done** must be reopened before another install. For notifications,
see [Review webhooks](review-hooks.md).

Choose **Test** to try a build:

1. Choose a connected Mac with a compatible device. Each card shows processor and memory use,
   free devices and whether the Mac can accept a session. A Mac short on memory may still have
   a running device you can use. See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full).
2. Choose a device. Search by the fleet name, original name or model, or filter by system
   version. The list follows changes to device availability while you choose. On the hub's
   built-in fallback page, **Test** goes straight to the list of compatible devices.
3. On the device page, choose **Open**, then **Install Build** when the device is ready.
   On hubs with **Start QA**, use that button to review the Mac, device and build before
   taking the device. Confirm to start it if needed and request installation. If offered,
   clearing the app's data applies only to this installation and starts unchecked. After
   installation, choose **Launch** to open the app.

The Mac must allow browser installs and still asks for approval.

Opening or reloading a build link does not take a device, install an app or clear data. Choose
**Resume Session** to return to an existing session. Switching devices removes the build from
the address.

Open the build in **Builds** or choose **Build Review** beside the device to see the same
discussion. **Comments** shows the oldest first. Anyone on the team, including a Viewer, can
post text, one PNG, JPEG or WebP image, or both. Copy a comment's link to bring a teammate to
that comment on the build, not into your device session. Drafts stay in the page while switching
tabs in the inspector. Leaving the review or ending the session discards the draft.

**Recordings** lists the team's downloads and time left. Each is available for 72 hours. The
device page records only the mirror, not the discussion or audio. Open **Flow Runs** on the
build for automation results. **Schedule Deletion** keeps a build until its deadline (seven days
by default). Choose **Keep Build** before cleanup to cancel it. Cleanup runs on startup and hourly.

The hub reads `TETHER_MAX_BUILD_BYTES` (default 500 MiB), `TETHER_MAX_COMMENT_BYTES` (5 MiB per
image), `TETHER_MAX_RECORDING_BYTES` (2 GiB) and `TETHER_BUILD_TTL_DAYS` (7). The page limits
comment images to 5 MiB and the browser install protocol limits an app to 512 MiB. Set the
reverse proxy's upload size and timeout accordingly. Leave room for the temporary upload and
the processed build. The hub receives up to eight uploads at once, at most four from one person,
across their browser tabs and all of their tokens, so one CI token can run four jobs at once; run
screenshots and video chunks count too. Another upload waits up to five seconds for a turn, then
gets `503` with `Retry-After` and `X-Tether-Hub: busy`. The hub has stored nothing of it, so it can
be sent again as it is, and the `tether` command sends screenshots and video chunks again by
itself. A `503` without that header comes from the reverse proxy, which may have passed the
request on: check what the hub has before sending it again. A build, image or
recording upload may take up to 20 minutes. It ends with `408` if, over a minute, it sends less
than 32 KiB a second, or for a file under 37.5 MiB, less than a twentieth of the file, the pace
that finishes it within 20 minutes. Whatever the file's size, it must also send at least 4 KiB a
second, 240 KiB a minute, or the rest of the file if that is less, so a file under 240 KiB
arrives within a minute. An upload on a slow connection finishes as long as it keeps up that
pace. Sending a library build to a device with `install_app` does not use an upload turn:
the hub sends up to eight stored builds at once, at most four for one person, and one waits up
to five seconds for its turn. The first download of a build takes one of those turns while the
hub works out the build's checksum. If none comes within five seconds, the download gets the
same `503` with `Retry-After` and `X-Tether-Hub: busy`, and can be asked for again.

## Uploading from CI

With a build-write API token in the job's secret environment, use
[`tether-fleet builds upload`](fleet-cli.md#upload-a-build) or the HTTP request below.

Create a write token under **Settings → Tokens**. Protect it as a masked CI secret. The example
passes the authorization header through standard input rather than a command-line argument.
Keep shell tracing off. Use the HTTPS address of your own fleet, not a Mac's token or address.

```sh
printf 'Authorization: Bearer %s\n' "$TETHER_HUB_API_TOKEN" | \
  curl --fail-with-body --silent --show-error --header @- \
    --form 'file=@Notes.app.zip' --form-string 'label=staging' \
    --form-string "comment=Built from $CI_COMMIT_SHA" \
    https://fleet.example.com/api/v1/builds
```

For a remote build, send one multipart text field named `url` in place of the
`file` part. Keep signed URLs out of logs and shell history.
The JSON result includes `id` and `app_id`. Optional form fields are `app_id`, `status`,
`version_name`, `build_number`, `label` and `comment`. API tokens can read `/api/v1/fleet`,
`/api/v1/apps`, `/api/v1/builds` and `/api/v1/runs`. A write token can also post to `/api/v1/comments`
with `build_id`, `body` and optionally one `attachment`. Don't mix tokens and browser cookies.
