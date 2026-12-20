# Miqat v0.1.0

Miqat is an offline-first prayer time app for Windows and Android.

This build includes live prayer countdowns and clock updates, location-based
prayer-time recalculation, offline city and timezone lookup, Qibla, Madhab and
minute-offset preferences, and prayer notification settings.

## Windows

Download `Miqat_0.1.0_windows_x64-setup.exe` and run it. The Windows installer
is unsigned, so SmartScreen may warn. Choose **More info**, then **Run anyway**.
The installer uses a per-user installation mode and does not require an
administrator account.

## Android

Download `Miqat_0.1.0_android.apk`, allow installation from your browser or file
manager, and open the APK. When prompted, allow location and notification
permissions.

## Known limitations

- This is an early release.
- The Windows and Android installers are not code-signed.
- The app is not published on the Microsoft Store or Google Play Store.
- Android device testing has been limited.
- The Android manifest in this build does not include
  `SCHEDULE_EXACT_ALARM`; the app may use an inexact allow-while-idle fallback.
- The Windows installer has not been run on a clean PC.

## Checksums

SHA256 values are listed in `SHA256SUMS.txt`.
