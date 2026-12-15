# Simulator cameras and microphone

The iOS Simulator has no camera. Tether gives apps it launches front and rear cameras that
can show a still image, a looping video, an animated test pattern or the picture from a Mac
camera (built in, Continuity Camera or connected). The two cameras can also
play different files at the same time. A PCM WAV file can supply the app's microphone.
Sources can change while the app runs.

The cameras and microphone are available in apps Tether launches with its simulator camera
library, typically your own builds. System apps such as Camera never load the library.

## Separate cameras and microphone input

`SimulatorSession.simulateMedia(back:front:audio:bundleID:stop:)` takes absolute file paths
on the Mac. Each call changes one or both cameras, changes the microphone, or stops everything.
For an app that uses all three inputs, set the camera files first and launch it with the audio call.

```swift
_ = try await session.simulateMedia(
    back: street.path, front: face.path, audio: nil, bundleID: nil, stop: false)
_ = try await session.simulateMedia(
    back: nil, front: nil, audio: voice.path, bundleID: bundleID, stop: false)
```

- `back` and `front` each accept a still image or looping MOV, MP4 or M4V video. Video plays
  without its soundtrack. Changing one position leaves the other independent feed running.
  The first positional source replaces the shared camera. An unconfigured lens shows black.
  The inspector shows the rear feed when both are set. Choosing a shared source or placeholder
  in the original camera controls replaces both positional feeds.
- `audio` takes a PCM WAV file. Set it before the app looks for a microphone. The app can open
  `AVCaptureDevice.default(for: .audio)` and add its input and an `AVCaptureAudioDataOutput`
  to a capture session. The file loops as 48 kHz signed 16-bit mono samples. Selecting another
  recording starts it at the beginning, leaving the cameras running.
- `bundleID` relaunches the app with the library. Omit it to update already injected apps
  or prepare feeds for the next launch. All injected apps on that simulator share the files.
- `stop: true` with all other arguments nil makes both cameras black and the microphone silent.
  Closing the simulator session also stops the inputs and removes the converted audio file.

## How it fits together

```
Tether (macOS)                                   App in the simulator
───────────────                                  ────────────────────
SimulatorMediaFeed                               TetherSimCamera.dylib
  shared camera ────────────► frames.tcf ──────►   AVCaptureSession
  independent cameras ──────► back.tcf ────────►   → samples, photos, movies, preview
                              front.tcf ───────►
  PCM WAV ──────────────────► microphone.pcm ──►   → audio sample buffers
```

1. **Launching.** `SimulatorSession.launchAppWithCamera` launches the app through `simctl launch`
   with `SIMCTL_CHILD_DYLD_INSERT_LIBRARIES` set to this library and
   `SIMCTL_CHILD_TETHER_CAMERA_FEED` set to the device's frame file. A simulator's apps are
   processes on this Mac, so they can read both paths. A running copy of the app is quit first.
2. **Frames.** `SimulatorCameraFeed` (in `Sources/TetherSimulator/Camera`) turns the source into
   portrait frames, 1080×1920 on an iPhone and 1440×1920 on an iPad, scaled to fill and centred.
   Each stream writes its own file under `<device data>/tmp/dev.tether.camera/`. The format in
   `Sources/TetherCameraFeed/include/TetherCameraFeed.h` uses a 4096-byte header with a sequence
   lock, then the pixels. Both sides compile that C code, so they agree on the layout.
3. **Audio.** `MicrophoneFile` converts the WAV in chunks on the Mac and atomically replaces
   `microphone.pcm` next to the frame files. Each app reads 1,600 samples per frame tick and
   shares the same block between its audio outputs. This takes no input from the Mac's microphone.
4. **The app's side.** `TetherSimCamera.m` picks the frame for each session's camera position.
   It provides AVFoundation discovery, permission,
   `AVCaptureDeviceInput`, `AVCaptureVideoDataOutput` (BGRA or 420v/420f at 30 frames a second),
   `AVCapturePhotoOutput` (a JPEG of the current frame), `AVCaptureMovieFileOutput` (video-only
   H.264 recordings) and `AVCaptureVideoPreviewLayer`. The session and outputs stay the app's
   real AVFoundation objects. AVFoundation's own calls see only the real inputs and connections,
   so its internal checks keep working.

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
  video playback, movie recording, simultaneous front and back capture, microphone samples,
  and stopping all feeds.

  ```
  TETHER_SIM_TESTS=1 TETHER_SIM_UDID=<booted simulator> \
      Scripts/heavy.sh swift test -j 8 --package-path Packages/TetherSimulator --filter CameraLiveTests
  ```

## Limits

- To use both lenses concurrently in one app, create two `AVCaptureSession` instances.
  `AVCaptureMultiCamSession` and explicit multi-camera connection graphs are unsupported.
- The simulated microphone supplies `AVCaptureAudioDataOutput` only. It does not change the
  simulator's system audio route, `AVAudioEngine` taps or `AVAudioRecorder`.
- `AVCaptureMetadataOutput` accepts its settings but never reports barcodes or faces.
- Photos are always JPEG; RAW, ProRAW and HEIF settings are ignored.
- Rotation, zoom, focus, exposure and torch settings are accepted and have no effect.
- `UIImagePickerController` with the camera source is not supported.
