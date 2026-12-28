# How long does it take to open a Fleet review?

A reviewer opens the build link in a pull request, checks a change and posts a comment. The developer follows the comment link. These tests measure the parts Fleet handles. To try the whole review, [watch the recording](https://tethercli.space/fleet/#review-film) or [run a pilot with a teammate](fleet-pilot.md).

## One Mac, two browser accounts

In all 30 trials, the developer opened the right comment on the right build. A separate check without a sign-in returned HTTP 401 and no comment text.

| Action | Median | 95th percentile | Slowest |
| --- | ---: | ---: | ---: |
| Upload the 970 KB iOS simulator ZIP | 113 ms | 133 ms | 133 ms |
| Open the build and see the review request | 107 ms | 127 ms | 130 ms |
| Open the link to the reviewer’s comment | 103 ms | 135 ms | 153 ms |

The hub, uploader and both browsers ran on the same Mac over loopback HTTP. The three rows are separate measurements. None includes compilation, signing in, starting or controlling a simulator, reading the request or writing a reply. Your network, proxy and app size affect these times.

<details>
<summary>Check the individual times</summary>

Times are in milliseconds, in the order recorded. The summary above excludes the three warm-ups.

| Trial | Upload | Build link | Comment link |
| ---: | ---: | ---: | ---: |
| Warm-up 1 | 187.72 | 156.00 | 116.50 |
| Warm-up 2 | 109.76 | 126.60 | 104.40 |
| Warm-up 3 | 126.49 | 111.30 | 116.60 |
| 1 | 118.62 | 107.10 | 102.50 |
| 2 | 112.56 | 109.00 | 102.30 |
| 3 | 110.48 | 108.30 | 117.90 |
| 4 | 110.83 | 108.90 | 103.00 |
| 5 | 110.09 | 105.40 | 103.60 |
| 6 | 111.26 | 100.90 | 100.20 |
| 7 | 114.10 | 101.90 | 103.10 |
| 8 | 112.25 | 95.90 | 101.90 |
| 9 | 113.95 | 104.50 | 102.20 |
| 10 | 133.08 | 129.80 | 102.00 |
| 11 | 111.61 | 100.20 | 152.90 |
| 12 | 124.68 | 122.10 | 103.50 |
| 13 | 122.57 | 107.30 | 134.50 |
| 14 | 115.74 | 107.20 | 102.90 |
| 15 | 113.13 | 107.00 | 101.90 |
| 16 | 111.88 | 101.10 | 102.50 |
| 17 | 112.97 | 104.60 | 117.30 |
| 18 | 113.23 | 93.60 | 117.90 |
| 19 | 110.45 | 110.10 | 103.00 |
| 20 | 111.54 | 108.00 | 102.00 |
| 21 | 112.63 | 107.20 | 102.90 |
| 22 | 114.41 | 109.10 | 101.40 |
| 23 | 112.29 | 106.00 | 117.00 |
| 24 | 119.94 | 125.30 | 104.00 |
| 25 | 119.40 | 117.50 | 117.80 |
| 26 | 123.76 | 127.00 | 118.50 |
| 27 | 116.31 | 104.80 | 118.30 |
| 28 | 132.52 | 109.20 | 103.30 |
| 29 | 111.48 | 96.00 | 110.50 |
| 30 | 112.52 | 97.10 | 102.40 |

</details>

### Repeat the test

On December 27, 2026, the test used an Apple M5 Pro with 24 GB of memory, macOS 27.2.1, Xcode 27.2 and headless Chrome 159.0.8154.113. The [Tether source revision](https://github.com/ldakhoa/tether/commit/82715c42989a00ec0790dcaa911ef2b621b5e21d) was built with `make standalone DEBUG=1 JOBS=6`. This is a development build after 0.8.0.

1. Start a [test hub](fleet-hub.md) on loopback. Use a build-write token for uploads. In two separate browser contexts, sign in once as a Viewer and as the developer who administers the test hub. Set both viewports to 1280 × 820 at 1×.
2. Prepare a ZIP containing one iOS simulator app. The sample was [Lakeside](../Tools/LakesideDemo/README.md) with the booking dates on the confirmation, version 2.4.0, build 128. The ZIP was 969,823 bytes. Reuse the same file and give each upload a different `--build-number`, label and review request.
3. Time [`tether-fleet builds upload`](fleet-pilot.md#link-the-build-to-a-pull-request) from starting a new CLI process until it returns the build JSON. Check the response has the expected build number and a new ID.
4. In the Viewer’s browser, open the build link from a blank tab. Read `performance.now()` on the first animation frame where the request text is in the viewport. Check the full text and the **Test** button.
5. Post a comment containing the build number. Choose **Copy link to comment**. Check the build ID in the link and open it in the developer’s browser. Use the same frame check, this time on the linked comment. Verify the author, the text and the comment ID.
6. Navigate both tabs back to a blank page between trials. Keep their sign-ins and caches. Run three warm-ups, then 30 trials in sequence. Count failures and keep the slow results.

Browser times start at navigation and end when the expected element has visible layout. They include loading the page and fetching the discussion. They stop before the display paints the frame. The median averages the two middle times. The 95th percentile is the 29th fastest of 30. The table rounds to the nearest millisecond.

## How many people can review at once?

These 30 trials ran in sequence. A separate [simulator capacity test](benchmarks.md#slim-simulators) on a 24 GB Mac reached two full or four slim iPhone 17 simulators on iOS 26.3 before a memory warning. Each configuration ran once, with no app open. A running app, video and other work on the Mac all need memory.

For a useful estimate, try your largest build on your usual network. Add one reviewer at a time, each on a different simulator. Track the wait for a device, time to the first usable screen and when memory pressure rises. Repeat while CI is busy if it shares the Mac.
