# Miqat

Miqat is a cross-platform, offline-first prayer-time application built with Rust.
It uses Tauri v2 for native integration, Leptos for the WASM interface, and shared
serde types for frontend/backend communication.

## Milestone 1: workspace

- `shared/`: serde types shared by WASM and native code
- `backend/`: prayer calculations, cities, settings, scheduling helpers
- `frontend/`: Leptos UI compiled to WebAssembly
- `src-tauri/`: Tauri desktop/Android host

## Location sync

On first launch, Miqat automatically requests the device location. Android uses
the Tauri geolocation plugin; desktop uses the WebView Geolocation API. A fix
is resolved locally with `tzf-rs`, matched to the nearest bundled city when one
is available, and used to recalculate prayer times. The app checks again when
resumed and only resyncs on resume after moving more than 25 km. Permission state
is rechecked on launch and resume; an unrequested permission gets a short
privacy explanation before the OS prompt. Denied permission and disabled
location services have separate actions and messages.

Coordinates and timezone are stored in the local settings file. No IP lookup or
other online location fallback is enabled. If permission is denied or location
services are unavailable, the saved location remains usable; the Location tab
offers a shortcut to the operating system's location settings. The bundled
city list is used only for offline display names; if it has no nearby entry,
Miqat keeps the GPS coordinates and displays “Current location.” Prayer
calculation angles are selected by region in the backend, with a global default.
The Location tab's Preferences section keeps Madhab and minute offsets, and
provides prayer alert and pre-Adhan reminder controls.

Location changes reset alerts. Desktop schedules the next prayer notification;
Android replaces its scheduled prayer notifications for the next seven days.
The Android notification plugin manifest supplies `POST_NOTIFICATIONS`, and
the geolocation plugin manifest supplies both coarse and fine location
permissions. After `cargo tauri android init`, add exact-alarm permission to
`src-tauri/gen/android/app/src/main/AndroidManifest.xml`:

```xml
<uses-permission android:name="android.permission.SCHEDULE_EXACT_ALARM" />
```

Android may use its allow-while-idle inexact fallback if exact-alarm access is
not enabled in system settings.

On Windows, build releases with `.\scripts\build-release.ps1`. It runs Tauri's
release build (including the Trunk frontend build), fails clearly if Miqat is
still running, verifies the freshly written `target\release\miqat.exe`, and
repairs the desktop shortcut only when its target, working directory, or icon
is incorrect. The shortcut uses the embedded Miqat icon and fixed release path.
Keep the project in its current location; moving it requires rebuilding to
update the shortcut.

## Windows setup

```powershell
winget install --exact --id Rustlang.Rustup
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
rustup default stable
rustup target add wasm32-unknown-unknown
rustup target add aarch64-linux-android
rustup target add armv7-linux-androideabi
cargo install trunk tauri-cli --locked
```

On Windows, install the Visual Studio 2022 Build Tools C++ workload and ensure
WebView2 is available.

## Android setup

Install JDK 17, Android SDK Platform 35, Android Build Tools, Android NDK, and set:

```powershell
$env:JAVA_HOME = "C:\Program Files\Microsoft\jdk-17"
$env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"
$env:ANDROID_NDK_ROOT = "$env:ANDROID_HOME\ndk\<installed-ndk-version>"
```

Then initialize and run the mobile project:

```powershell
cargo tauri android init
cargo tauri android dev
```

The Android manifest must include `POST_NOTIFICATIONS`,
`SCHEDULE_EXACT_ALARM`, and `ACCESS_FINE_LOCATION`. Tauri's notification,
geolocation, and store plugins provide the corresponding runtime capabilities.

## Run

```powershell
trunk serve --config frontend/Trunk.toml
cargo tauri dev
```

For an Android development build:

```powershell
cargo tauri android init
cargo tauri android dev
```
