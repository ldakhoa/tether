# Review an iOS build with one Mac

Ask a teammate to check one change from a Windows or Linux laptop. Can you reproduce what they saw using just their comment?

Fleet is open source and in beta. [Try the guided Android demo](https://fleet-demo.tethercli.space/) with sample data, or use your own iOS build below.

## For the developer

1. [Set up Fleet](team-simulators.md#set-up-a-fleet) on a dedicated Apple silicon Mac with macOS 26 or later, Xcode and an iOS simulator. Run the [hub](fleet-hub.md) on the same Mac and give it a private HTTPS address.
2. [Upload a trusted build](team-simulators.md#upload-a-build). Put one simulator `.app` at the top level of a ZIP file. A signed `.ipa` needs a physical device. Check that the app works with a test account.
3. Invite your teammate privately as a **Viewer**. Send them the build link and a specific question. If you use a pull request, add both there.

> Can you try Lakeside build 128 on an iPhone 16 Pro? Book the cabin for June 12–15 and check the dates on the confirmation.

Keep personal accounts and files off the test Mac. Every member can pair with it, and [simulator apps can access the Mac user’s files](fleet-security.md#what-an-installed-build-can-reach).

### Link the build to a pull request

[Watch the 45-second review](https://tethercli.space/fleet/#review-film). We recorded it with two sample accounts and a local Gitea pull request. The sample project’s build script adds the Fleet link. You can also paste the link into a pull request yourself.

Use a separate upload job on a Mac runner with `jq`. Set `TETHER_HUB_URL` to the hub’s origin. Give the job a [build-write token](fleet-cli.md#upload-a-build) as `TETHER_HUB_API_TOKEN`. Keep the token in the job’s secret store and out of pull request code. Start with a trusted simulator app in a clean directory.

```sh
set -eu
ditto -c -k --keepParent LakesideDemo.app LakesideDemo.app.zip
tether-fleet builds upload LakesideDemo.app.zip --label "PR #1" \
  --comment "Book Lakeside for June 12–15. Are the dates on the confirmation?" \
  --json > build.json
build_id=$(jq -er '.id | numbers' build.json)
printf '%s/?build=%s#builds\n' "${TETHER_HUB_URL%/}" "$build_id"
```

Replace the example app and label with your own. Put the printed URL in the pull request’s build check. Fleet assigns each upload an ID. It can differ from the app’s build number. A later push won’t change which build opens at that link. Only share it with people who can sign in to the hub.

## For the reviewer

You need your invitation and a browser on Windows, Linux, or macOS.

1. [Join the team](team-simulators.md#join-your-team). In **Builds**, choose **Test** next to the requested build. Select the Mac and a free simulator.
2. Choose [**Start QA**](fleet-device-control.md#start-qa-from-a-build), check the build, Mac and device, then confirm. Ask the person at the Mac to approve the install if prompted. Choose **Launch** when the install finishes. If your hub shows **Install Build** instead, select it and open the app on the simulator.
3. Try the change. In **Build Review**, describe the device, OS, action and result. Include the exact error if you see one.
4. Choose **Copy link to comment** and share the link on the pull request. The developer can open your comment from their account while you keep control of the simulator.
5. Sign out of the app and choose **End Session**. If you close the tab by accident, you have five minutes by default to reconnect under **Devices → Waiting for you**.

For the sample request, a short reply is enough.

> iPhone 16 Pro, iOS 26.3.1. I tapped Reserve and the confirmation showed June 12–15.

If you also review the Android build, describe what you expected to see.

> Pixel 9, Android 15. I picked June 12–15 and tapped Reserve. I expected the same confirmation but got “Booking failed.”

## Before you invite another team

- Could the developer repeat the steps without a call? Compare time to first feedback and the number of Mac approvals with your usual process. [Repeat the benchmark](fleet-benchmarks.md) with your own app and network.
- After cleanup, reopen the simulator. If a test account or its data remains, check [session isolation](fleet-security.md#isolation-between-sessions) and [disposable devices](fleet-disposable-workers.md) before sharing it again.
- Check [what the operator can see](fleet-security.md#what-the-hub-can-and-cannot-see). Decide when to [delete builds and recordings](fleet-security.md#what-the-hub-stores-and-how-to-delete-it).
- If you created a temporary account, [remove it](fleet-people.md) and verify it can no longer open the discussion. If you use a [company sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy), check [who can join](fleet-people.md#people-who-sign-in-through-a-company-sign-in-proxy).

[Architecture](fleet-architecture.md) · [Operations](fleet-operations.md) · [Agents and CI](fleet-agents.md) · [Release notes](https://github.com/ldakhoa/tether/releases) · [Report a security issue](../SECURITY.md)
