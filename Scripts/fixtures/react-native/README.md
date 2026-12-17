# React Native field checks

The same four field scenarios run against [Flutter](../flutter/) and React Native. The
React Native sample uses controlled TextInput components. Each field has a
testID. A separate label appears when JavaScript receives the expected value
after filtering. The password field never displays its contents in a label.

Run from the repository root with Node.js 22.11 or newer and npm on PATH.
Both commands download the pinned React Native 0.85.3 template, build a
release app with a local JavaScript bundle, and use disposable test devices.
They do not need a Metro server.

- `make test-flow-react-native` requires CocoaPods 1.16.2 and an installed
  iOS 26.3 simulator runtime. Set `FLOW_IOS` to select another runtime.
- `make test-flow-react-native-android` requires JDK 17, Android SDK platform
  36, build tools 36.0.0, NDK 27.1.12297006, CMake 3.22.1 and the Android 35
  Google APIs arm64 emulator image. Set JAVA_HOME to the JDK and ANDROID_HOME
  to the SDK. The build disables automatic SDK installation.

## Observations on 0.85.3

On iOS 26.3 and Android 15 the ordinary field exposed its identifier, focus
and Unicode value. The password field exposed its secure trait. Tether returned
no password value. Tapping a field brought up the keyboard. The iOS check uses
the lower-screen key labels from the English simulator. Android reads IME
geometry and waits out keyboard transitions.

On iOS the direct edit initially reported success before the controlled input
restored its value or moved focus. Checking the original responder after 200 ms
caught both cases. Keeping just the digits from `é42` counts as a change on
iOS. On Android a replacement requests the exact value, so both `é!` and
`é42` return unconfirmed. In both cases check the app's own result before
retrying. An update later than the verification window can still go undetected.

On the disposable Android emulator the test disables stylus handwriting before
launch. Gboard's first-use handwriting tutorial can cover the fields and take
the next tap. Each field receives one tap and the test waits for both focus
and an observable keyboard before sending text.
