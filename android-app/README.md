# Vahikosha for Android

Native Kotlin app. Two modules:

- `core/` — plain Kotlin (JVM). Pairing QR parsing, the pinned TLS connection to the
  office server, signed device sign-in. No Android dependency, so it is tested with
  ordinary JUnit.
- `app/` — the Android app (Jetpack Compose). Device key lives in the Android Keystore
  (StrongBox when the phone has it). Icons are Lucide, the same family as the Windows app.
  Colours, spacing and type come from `design-tokens/dist/VkTokens.kt`.

## Build on your PC

1. Install Android Studio (it brings the Android SDK and JDK 21).
2. Open the `android-app` folder in Android Studio and let Gradle sync.
3. Run the `app` configuration on a phone or emulator (Android 9 or newer).

`app` is only included when Gradle can find an Android SDK (`ANDROID_HOME`,
`ANDROID_SDK_ROOT` or `sdk.dir` in `local.properties`). Without one, only `core` builds.

## Tests

```
./gradlew :core:test
```

The live test pairs a phone against a real office server. Start one first
(`cargo run -p vk-server -- run --dev`, see the top-level README), then:

```
VK_TEST_SERVER=1 ./gradlew :core:test   (gradlew.bat on Windows)
```

## Pairing a phone

On the office PC the Owner opens **Administration › Devices › Pair a device** and shows
the QR code. On the phone tap **Scan the pairing QR code**. The phone checks the server's
security number from the QR code before it sends anything, then waits until the Owner
approves it. If the camera can't be used, enter the PC address, security number and
pairing code by hand.
