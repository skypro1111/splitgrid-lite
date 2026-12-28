# SplitGrid Remote for Android

Native Android companion app for SplitGrid Remote, built with **Kotlin**, **Jetpack Compose**, and **Material 3** directly on top of the shared Rust mobile core (`crates/sg-remote-core` via UniFFI).

## Project Structure

- `:core` (`android/core/`): Android Library module bundling the Rust `libsg_remote_core.so` (`arm64-v8a`, `x86_64`), JNA (`net.java.dev.jna:jna:5.15.0@aar`), and UniFFI-generated Kotlin bindings (`uniffi.sg_remote_core.*`).
- `:app` (`android/app/`): Jetpack Compose application (`applicationId = "dev.splitgrid.remote"`):
  - `auth/`: WorkOS OAuth2 PKCE via Chrome Custom Tabs (`splitgrid://callback`) + Android Keystore AES-256-GCM token storage.
  - `net/`: OkHttp WebSocket relay client (`RelayClient`), streaming `/api/upload` & `/api/file` (`FileTransferClient`), and `/api/push` REST client (`PushClient`).
  - `state/`: `AppViewModel` wrapping `ViewStore`, `CacheStorage` (`ViewCache` persistence), `SettingsStorage` (including `MuteSet`), and `UploadManager`.
  - `push/`: `SplitGridMessagingService` (FCM) & `NotificationHelper` (`splitgrid_alerts` channel + session deep linking).
  - `ui/`: Material 3 dark theme (`#141414` / `#1A1A1A`), `LoginScreen`, `HomeScreen`, `WindowsScreen`, `WindowScreen`, `WorkspaceScreen`, `ChatScreen` (Markdown + Unicode LaTeX math, tool calls, interactive permissions/questions, slash/model/resume autocomplete, photo/file/clipboard attachments, file preview), `SshTerminalScreen` (interactive VT100/xterm terminal emulator + quick-key toolbar + Fit/Mac resize), and `SettingsScreen`.

## Prerequisites

- **JDK 17+** (required by Android Gradle Plugin 8.7)
- **Android SDK** (API 35) & **Android NDK** (e.g. `28.1.13356709`)
- **Rust toolchain** with Android targets (`aarch64-linux-android`, `x86_64-linux-android`) and `cargo-ndk`

## Building

### 1. Build the Rust Mobile Core & UniFFI Kotlin Bindings

From the repository root:

```bash
ANDROID_HOME="$HOME/Library/Android/sdk" \
ANDROID_NDK_HOME="$HOME/Library/Android/sdk/ndk/28.1.13356709" \
scripts/build-mobile-core.sh
```

(Pass `--release` for optimized native libraries. This populates `android/core/src/main/jniLibs/` and `android/core/src/main/java/uniffi/sg_remote_core/sg_remote_core.kt`.)

### 2. Run Unit Tests & Assemble Debug APK

From `android/`:

```bash
export JAVA_HOME="/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home"
export ANDROID_HOME="$HOME/Library/Android/sdk"

./gradlew :app:testDebugUnitTest :app:assembleDebug
```

The debug APK is written to `android/app/build/outputs/apk/debug/app-debug.apk`.

## Push Notifications (Firebase Cloud Messaging)

The Gradle build applies `com.google.gms.google-services` **conditionally** only when `android/app/google-services.json` exists, so local debug builds succeed immediately without private Firebase credentials.

To enable FCM push notifications in your build:

1. Create an Android app with package name `dev.splitgrid.remote` in the Firebase Console.
2. Download `google-services.json` and place it at `android/app/google-services.json` (git-ignored).
3. Configure `FCM_SERVICE_ACCOUNT_JSON` (or `FCM_SERVICE_ACCOUNT_FILE`) on your SplitGrid Remote relay server.
4. Rebuild with `./gradlew :app:assembleDebug`.
