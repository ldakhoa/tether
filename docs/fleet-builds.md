# Builds and reviews

Upload builds to the hub of a [fleet](fleet.md), test them on devices and review the results.

In **Builds**, drop one build anywhere on the page, or choose **Upload Build** and browse for it.
You can drop the `.app` folder that Xcode built as it is: the page compresses it into a ZIP before
sending it. A folder can only be dropped, not chosen with **browse**. If the browser cannot read the
folder, compress it in Finder and use the ZIP. A file of another kind, an empty one or one over the
hub's size limit is refused at once, before anything is sent.

The hub finds the app by the identifier in the build, or adds it. Choose an **App** yourself only to
add the first build for another platform to an app that has none for it yet. The choice does not
move a build whose identifier already belongs to another app. You can also set a review status and
a label. To override the version or build number shown in the library, expand **Version and build
number**. Choose **Upload** to send the file. The bar shows how much has been sent, then keeps moving
while the hub checks the build. The page opens the build and says which app it was added to.

To import a build from a link, choose **From URL**, paste a direct HTTPS download
link, and choose **Import**. The hub fetches the file without your browser’s cookies.
Use a public DNS name on port 443 and a link that works without signing in. A temporary
signed link is fine. The hub follows up to three HTTPS redirects. It applies the same
size limits and package checks as a file upload. **Stop waiting** leaves the import
unconfirmed. Check **Builds** before trying again.

An iOS download link ending in `.zip` or `.app` must return a ZIP with one `.app` at its root. If
the link shows the contents of a folder, zip that folder first. You can also link directly to a
`.tar.gz`, `.tgz`, signed `.ipa` or `.apk` file.

The build list shows the iOS target and minimum OS when known. **Test** in the browser
uses virtual devices. Device builds remain available for lab use. Open a review and
choose **Download build** to get the stored file. Reopen a **Done** review first. If
the file is missing, you can still read the review. The author or an administrator can
choose **Delete** beside a comment and confirm removal of the comment and its image.

For iOS, put one simulator `.app` at the root of a `.zip`, `.tar.gz` or `.tgz` archive. For
Android choose an `.apk`, not an app bundle (`.aab`). The hub checks paths, links, archive sizes and metadata. It packages the iOS app for transfer to
the Mac and preserves the original APK. These checks do not verify a publisher's signature or make
an untrusted app safe to run. A build for real iPhones and iPads is a kind of its own: see
[Builds for real devices](#builds-for-real-devices).

An APK is accepted whatever native code it holds, and the build's answer lists its ABIs in `abis`.
An emulator on a Mac with Apple silicon runs `arm64-v8a` only, so installing an APK whose native
libraries lack it is refused before anything is sent: "This APK has native code for x86_64 only,
and this device needs arm64-v8a." Include `arm64-v8a` in the build. The same holds for a device that
runs several, and the sentence then names them all. A Mac running an earlier version does not say
what its emulators run, and the install is then left to the emulator.

The hub finds an app by its identifier for that platform, or adds it. An app can have different
identifiers for iOS and Android. Choose **Manage App** to move a platform to another app, separate
it into its own app, rename an app or delete it. Comments, recordings and run results stay with
the build. **Deleting an app immediately deletes its builds and their associated material.**

## Builds for real devices

A [lab phone](fleet-lab-phones.md) runs builds made for real devices. Upload the signed `.ipa` that
Xcode exports, or the signed `.app` in one of the archives above. The hub reads from the
executable whether an iOS build is for a simulator or for a real device, shows it in `target`, and
installs each only where it runs: a simulator build is refused for a phone and a device build for a
simulator, before anything is sent, and the Mac checks again before it installs. A build with
slices of both kinds is refused at upload.

```sh
tether-fleet builds upload Notes.ipa --label staging
tether-fleet builds list --platform ios --target device
tether-fleet builds latest --app-id 7 --platform ios --target device
```

Without `--target`, `builds latest --platform ios` gives the newest simulator build, as it always
did. A list without it holds both kinds.

- The app must be signed with a provisioning profile that contains the lab phones: a development,
  ad hoc or enterprise profile. The hub refuses a device build without one. It keeps the app's own
  files byte for byte, never signs or re-signs, and has no place for a certificate or key. From an
  `.ipa` it keeps only the app itself.
- Whether the profile has expired and contains the phone is checked on the phone's Mac before the
  install. The refusal says which of the two it is and names nothing from the profile.
- An app that declares a newer iOS than the phone runs (`minimum_os`) is refused before it is sent.
- An APK serves emulators and Android phones. Its ABIs are compared with the phone's own.

## Who appears on a review

When an administrator removes someone, their builds, image comments and recordings
stay available under the usual access and retention rules. On the next load, their
builds, recordings and comments say **Removed member**.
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

## Previewing deletion

An Admin, Developer or QA member can open one build and choose **Preview Deletion**.
Check the app, build ID, version and build number. The file size covers only the build
archive. Other builds of the same app and the app itself stay in the library.

Keep the build while someone is reviewing it or needs its history. Deleting a build
also removes its comments and images, recordings, flow runs with their results,
screenshots and videos, and queued review notifications. The preview counts records
still in storage, including expired recordings awaiting cleanup. Preserve any evidence
the team needs before considering removal.

A running flow blocks immediate deletion. **In Progress** is a warning that a review
may still be active. Ask the team about open reviews, preloads, installs and downloads.
The hub cannot rule out that activity, even when every count is zero. Reopen the
preview if anything changes.

**Close** leaves everything as it was. The preview grants no permission to delete,
reserves no files and leaves any scheduled deletion in place. Use **Keep Build**
before cleanup to cancel a schedule.

## Uploading from CI

With a build-write API token in the job's secret environment, use
[`tether-fleet builds upload`](fleet-cli.md#upload-a-build) or the HTTP request below.
To set up an app before its first build, use `tether-fleet apps create` or
[`POST /api/v1/apps`](fleet-api.md#post-apiv1apps).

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

An iOS build for a [lab phone](fleet-lab-phones.md) is uploaded the same way, as a signed `.ipa`
([Builds for real devices](#builds-for-real-devices)).

### A GitHub Actions job

This job uploads a build that an earlier job made, marks it for review and writes a comment. It
builds nothing itself. Store a Build write token as the repository secret `TETHER_HUB_API_TOKEN`.

```yaml
name: Send the build to the fleet
on: workflow_dispatch

jobs:
  upload:
    runs-on: ubuntu-latest
    env:
      TETHER_HUB_URL: https://fleet.example.com
    steps:
      - uses: actions/download-artifact@v4
        with:
          name: app
      - name: Upload, mark for review and comment
        env:
          TETHER_HUB_API_TOKEN: ${{ secrets.TETHER_HUB_API_TOKEN }}
        run: |
          build=$(tether-fleet builds upload Notes.app.zip --label "pr-${{ github.run_number }}" \
            --status "In Progress" --json | jq -er .id)
          printf 'Authorization: Bearer %s\n' "$TETHER_HUB_API_TOKEN" | \
            curl --fail-with-body --silent --show-error --header @- \
              --form-string "build_id=$build" \
              --form-string "body=Built from $GITHUB_SHA" \
              "$TETHER_HUB_URL/api/v1/comments"
```

The runner needs `tether-fleet` on its `PATH`. Setting a status at upload sends no
[review webhook](review-hooks.md); a later change of status does.

If the hub is on a private network, a GitHub-hosted runner cannot reach it. Use a self-hosted
runner inside the network (`runs-on: self-hosted`). Give that runner only the Build write token,
never a Mac's token, and do not let it run jobs from pull requests of forks: such a job could read
the token and reach the hub.

### Start QA from a build

Choose **Test** on a build, pick a Mac and a device, and confirm: see
[Start QA from a build](fleet-device-control.md#start-qa-from-a-build) for what the hub binds that
confirmation to. The Mac still asks before it installs.

To let a tester clear the app's data as part of the same start, mark a simulator or emulator as
disposable. In `device-pools.json`, in the Mac's `profiles` entry for that device, add
`"disposable_qa": true` beside its `traits`, keep the existing grants and restart the hub:

```json
{
  "session_id": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
  "model": "Example Phone",
  "os_version": "16.0",
  "traits": "form=phone",
  "disposable_qa": true
}
```

Do this only for a guest that holds nothing anyone wants to keep. A clear removes the chosen app's
data after another approval on the Mac; other apps, permissions and the iOS keychain can keep
state. A physical device never qualifies.
