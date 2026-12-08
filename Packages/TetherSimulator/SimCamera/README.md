# Simulator camera

The iOS Simulator has no camera. Tether gives one to apps it launches with the camera on, and
feeds it from this Mac: a still image, a video played in a loop, an animated test pattern, or
one of the Mac's cameras (built in, Continuity Camera or connected). The source can change
while the app runs.

Only apps Tether launches with the camera see it, which in practice means your own builds.
System apps such as Camera are launched by the simulator itself and never see it.

## How it fits together

```
Tether (macOS)                                   App in the simulator
───────────────                                  ────────────────────
SimulatorCameraFeed                              TetherSimCamera.dylib
  image / video / placeholder / Mac camera         (DYLD_INSERT_LIBRARIES)
  → portrait BGRA frames ──► frames.tcf file ──►   reads the newest frame ~30×/s
                                                   → AVCaptureDevice, sample buffers,
                                                     photos, movies, preview layer
```

1. **Launching.** `SimulatorSession.launchAppWithCamera` launches the app through `simctl launch`
   with `SIMCTL_CHILD_DYLD_INSERT_LIBRARIES` set to this library and
   `SIMCTL_CHILD_TETHER_CAMERA_FEED` set to the device's frame file. A simulator's apps are
   processes on this Mac, so they can read both paths. A running copy of the app is quit first.
2. **Frames.** `SimulatorCameraFeed` (in `Sources/TetherSimulator/Camera`) turns the source into
   portrait frames, 1080×1920 on an iPhone and 1440×1920 on an iPad, scaled to fill and centred.
   It writes them into `<device data>/tmp/dev.tether.camera/frames.tcf`. The file format is in
   `Sources/TetherCameraFeed/include/TetherCameraFeed.h`: a 4096-byte header with a sequence lock,
   then the pixels. Both sides compile that C code, so they agree on the layout.
3. **The app's side.** `TetherSimCamera.m` gives the app a back and a front camera that both show
   the file, through the AVFoundation calls an app makes: discovery, permission,
   `AVCaptureDeviceInput`, `AVCaptureVideoDataOutput` (BGRA or 420v/420f at 30 frames a second),
   `AVCapturePhotoOutput` (a JPEG of the current frame), `AVCaptureMovieFileOutput` (video-only
   H.264 recordings) and `AVCaptureVideoPreviewLayer`. The
   session and outputs stay the app's real AVFoundation objects; AVFoundation's own calls into
   them see only the real inputs and connections, so its internal checks keep working.

Changing the source rewrites the same file, so running apps see the change at once. Turning the
camera off marks the file stopped and the app sees black, as with a covered lens.

Call `SimulatorSession.setCameraFeedPlaceholder()` to show the animated test pattern at about
30 frames a second without a file or camera. The session reports it in
`cameraFeedStatus.isPlaceholder`. `SimulatorSession.hostCameras()` lists the connected cameras
with their names, unique IDs, and positions.

`SimulatorSession.setCameraFeedMirrorMode(_:)` updates preview layers in running apps. The
default, `.auto`, mirrors the front camera preview. `.on` mirrors both previews and `.off`
keeps both unmirrored. Sample buffers, photos, and recordings keep the feed's original orientation.

Apps can record through `AVCaptureMovieFileOutput` and receive its start and finish delegate
callbacks. A `.mp4` output URL selects MPEG-4. Other extensions use QuickTime. Stopping the
capture session also finalizes the movie. Recordings contain a video track only.

Choosing a Mac camera asks macOS for camera permission the first time (Tether's Info.plist
explains why). Tether's agent tool `set_camera_feed` asks the user before it shows a Mac camera.

## Building

The Tether app's build runs `Scripts/build-sim-camera.sh` and copies the result into
`Tether.app/Contents/Resources/TetherSimCamera.dylib`. To build it yourself:

```
Scripts/heavy.sh Scripts/build-sim-camera.sh           # when a source changed
Scripts/heavy.sh Scripts/build-sim-camera.sh --force   # always
```

The output, `SimCamera/build/TetherSimCamera.dylib`, is gitignored. It is built for the iOS
Simulator SDK (arm64 and x86_64, iOS 17 and later) and signed ad hoc, which the simulator accepts.
Tether looks for it, in order, at `$TETHER_SIM_CAMERA_LIBRARY`, in the app's Resources, and next
to the executable.

## Tests

- Unit tests (no simulator): `Scripts/heavy.sh swift test -j 8 --package-path Packages/TetherSimulator --filter Camera`
- Live test, which builds a small camera app (`Tests/TetherSimulatorTests/CameraFixtureApp.swift`),
  runs it without and with the camera, and checks colours, live switching and mirroring, a photo,
  video playback, movie recording, and off:

  ```
  TETHER_SIM_TESTS=1 TETHER_SIM_UDID=<booted simulator> \
      Scripts/heavy.sh swift test -j 8 --package-path Packages/TetherSimulator --filter CameraLiveTests
  ```

## Limits

- Only apps Tether launches with the camera get it; system apps such as Camera do not.
- `AVCaptureMetadataOutput` accepts its settings but never reports barcodes or faces.
- Photos are always JPEG; RAW, ProRAW and HEIF settings are ignored.
- Rotation, zoom, focus, exposure and torch settings are accepted and have no effect.
- `UIImagePickerController` with the camera source is not supported.
