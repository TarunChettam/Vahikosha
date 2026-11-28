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

## Working offline (Phase 2)

Parties and stock items come from Tally through the office server and are kept on the phone
in an encrypted database (SQLCipher, key sealed by the Android Keystore). Visit notes and
photos are saved on the phone first and queued; WorkManager sends them when there is a
network (every 15 minutes, and soon after each change). The sync rules live in `core`
(`Sync.kt`) and are tested on the JVM, including against a real server:

```
cargo run -p vk-server -- run --dev --data-dir <empty folder>
VK_TEST_SYNC=1 ./gradlew :core:test
```

## Pairing a phone

On the office PC the Owner opens **Administration › Devices › Pair a device** and shows
the QR code. On the phone tap **Scan the pairing QR code**. The phone checks the server's
security number from the QR code before it sends anything, then waits until the Owner
approves it. If the camera can't be used, enter the PC address, security number and
pairing code by hand.
