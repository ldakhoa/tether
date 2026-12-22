# Share simulators with your team

A Tether fleet lets your team test an app in a browser. A Mac runs the iOS simulators and
Android emulators. The **hub** is the website where your team picks a build, opens a device,
and discusses the results. One Mac can run both the hub and the devices.

- **Have an invitation?** [Join your team](#join-your-team). You don't need Tether, Xcode, or a Mac.
- **Setting up the first Mac?** [Set up a fleet](#set-up-a-fleet).
- **Have a build to share?** [Upload a build](#upload-a-build).

## Join your team

1. Open the private invitation link from your administrator. Enter your name and choose a
   password, then select **Join Fleet**. The link works once and expires after seven days.
2. Bookmark the hub address, not the invitation. Next time, sign in with the email address
   your administrator invited and the password you chose.
3. In **Builds**, find the app and version you want to test. If you only need a device, open
   **Devices**, find a free simulator, and select **Open** instead.

## Test a build

1. In **Builds**, select **Test** next to the build. Choose a Mac, then choose a free device
   with the OS version you need. Tether pairs your browser with the Mac automatically.
2. Wait for the device to start. Select **Install Build**. Opening the device alone doesn't
   install the build. If Tether asks for approval, have the person at the Mac approve the install.
3. Open the app on the device. Click to tap and drag to swipe. Use a test account: the next
   person to open the simulator might still be signed in.
4. Open **Build Review** and post your findings before you leave. Include the device, OS version,
   steps, and what you expected. For example:

   > iPhone 16, iOS 18. Add two items to the cart, then remove one. The badge still shows 2.
   > I expected 1. Reopening the cart updates the badge.

5. Copy the comment link to share the report. It opens the discussion, not your live session.
6. Sign out of the app and select **End Session**. The device becomes available after cleanup
   and any shutdown finish. If you close the tab instead, Tether reserves the device for you
   for five minutes by default. To reconnect, look under **Waiting for you** in **Devices**.

## Set up a fleet

This setup runs the hub and an iOS simulator on one Mac. Use a dedicated test environment.
Every fleet member can pair with the Mac without someone at the Mac approving the pairing.
Use only data you can share with the team and the [hub operator](fleet-security.md#what-the-hub-can-and-cannot-see).

### Prepare the Mac

1. On an Apple silicon Mac running macOS 26 or later, install Xcode and an iOS simulator runtime.
   Check that the Mac has at least one available iPhone or iPad simulator:

   ```sh
   xcrun simctl list devices available
   ```

   If the list is empty, create a simulator in Xcode before you continue.
2. Install the `tether` command. Releases after 0.6.1 include the fleet hub:

   ```sh
   brew install ldakhoa/tether/tether
   ```

   If Homebrew still offers 0.6.1 or older, install the
   [build prerequisites](../README.md#building-from-source) and build it from a checkout instead:

   ```sh
   make standalone
   export PATH="$PWD/build/standalone/bin:$PATH"
   ```

   If the Tether app is running on this Mac, quit it. The app and a hub that joins this Mac can't
   run at the same time.
3. Create the first administrator account. Enter your email and password when prompted.

   ```sh
   tether hub admin init
   ```

   Use the same macOS account for the remaining commands. On an existing hub, creating the first
   administrator disables shared join links and signs out anyone using them.

### Check the setup locally

1. Start the hub and connect this Mac to it:

   ```sh
   tether hub serve --join --name "Test Mac"
   ```

2. On the Mac, open `http://localhost:48640/account` and sign in. In **Devices**, open a
   simulator on **Test Mac**. When you see its screen, select **End Session**.
3. Press Control-C in the terminal to stop the local test. The hub keeps your account and
   the Mac's registration. Don't send teammates the `localhost` address. It only works on this Mac.

### Give your team access

1. Choose a hostname your team can reach. In this example, replace `fleet.example.com` with
   that hostname. On the Mac, configure an [HTTPS reverse proxy](fleet-hub.md#over-https) to forward
   requests to `http://127.0.0.1:48640`. Preserve the `Host` and `Origin` headers and support
   WebSocket upgrades. The proxy provides the TLS certificate, not Tether.
2. Restart the hub in the same terminal and leave it running:

   ```sh
   tether hub serve --join --public-origin https://fleet.example.com
   ```

3. From another computer, optionally check that the address reaches the hub
   with `tether-fleet doctor hub --hub https://fleet.example.com`. This checks
   HTTPS and Fleet health without sending credentials. It does not check
   that the proxy passes the `Host`, `Origin` and WebSocket upgrade headers
   on: signing in and opening a device does.
   Sign in at `https://fleet.example.com/account`. Open a simulator
   and verify that you can interact with it. Select **End Session**.
4. In **Settings → Team**, enter a teammate's email address. Choose **Viewer** to let them
   test and comment, or **Developer** or **QA** if they also need to upload builds.
5. Select **Create Link** and send the link privately to that person. Repeat for each teammate.
   A shared join link doesn't give the team a build library or individual device sessions.

## Upload a build

Administrators, developers, and QA members can upload builds. Use a build from a trusted source.

1. Prepare the file for the target device:
   - **iOS simulator:** Build for a simulator, not a physical iPhone. From the folder containing
     the `.app`, run `ditto -c -k --keepParent MyApp.app MyApp.app.zip`. Replace `MyApp` with
     your app's name. The archive must contain one `.app` at the top level. Don't upload an `.ipa`.
   - **Android emulator:** Use an `.apk`, not an `.aab`.
2. In **Builds**, select **Upload Build** and choose the file. The hub groups builds by app
   and version. Check that the new build appears under the expected app.
3. [Test the build](#test-a-build) before you ask a teammate to review it.

## Troubleshoot the first session

| Problem | What to check |
| --- | --- |
| The invitation no longer works. | If you already joined, sign in at `/account`. Otherwise, ask the administrator for a new link. |
| Sign-in works, but the device won't connect. | Check that the Mac is online and the proxy forwards WebSocket upgrades. If the hub reports a missing browser page, rebuild with `make standalone` and restart the hub. |
| All matching devices are busy. | Choose another OS version or wait for a teammate to end their session. If the Mac is at capacity, check its [load limits](fleet-sessions.md#when-a-mac-is-full). |
| You can't install a build. | Check that the device has started and matches the build's platform. If the review is **Done**, ask a developer or QA member to reopen it. |

[Troubleshoot a fleet](fleet-troubleshooting.md) covers the hub's own messages, Macs that do not
connect, sign-in, devices and CI.

To keep the hub running after you close the terminal, [start it at login](fleet-operations.md#start-at-login).
For the next hub, `tether hub init` does the first administrator, the address and the service
[in one go](fleet-operations.md#set-up-a-hub).
To expand the fleet, [connect another Mac](fleet-macs.md#adding-macs) or
[connect agents and CI](fleet-agents.md).
