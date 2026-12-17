# Flutter field checks

With Flutter on PATH, run `make test-flow-flutter` on a Mac with the iOS 26.3
simulator runtime or `make test-flow-flutter-android` with the Android 35 Google
APIs arm64 image, JDK and Android SDK installed. Set `FLOW_ANDROID_NDK` to an
installed NDK version if the Flutter default is unavailable. The Android build
disables automatic SDK installation. Both tests create disposable devices.

The sample enables semantics and assigns a stable identifier to each field.
An Accepted label appears only when the app's change callback sees the expected
value. This gives the tests a second observation independent of the field's
accessibility value, including for the password field.

With Flutter 3.50.3 on Android 15, tapping the first field brought up the keyboard.
Android reported the focused field, its identifier and password state. The digits
field accepted the accessibility action for both `é!` and `é42`. In the first
case the accessibility value still echoed the request after 250 ms, but the
cursor stayed at zero. In the second case the app received `42`. The last field
accepted the input and moved focus. All three edits must return unconfirmed.
The checks cannot distinguish every predicted value from an accepted one,
especially if the cursor already coincides with the requested end position.

For the iOS observations, see [Direct typing](../../../docs/remote.md#direct-unicode-typing).
