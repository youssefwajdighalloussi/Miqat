# Agent rules

This is the single source of truth for repository work.

1. After ANY change to app code, configuration, assets, or dependencies, run `scripts/build-release.ps1` before finishing and confirm the shortcut points to the fresh stable copy. A code task is not complete until that has run. Documentation-only changes do not require the build script.
2. Never finish with only `cargo build`, `cargo tauri dev`, or `trunk serve`. Development mode does not update the desktop launcher.
3. Never point the shortcut at a versioned folder, temporary path, Cargo target folder, or development-server URL. Never commit a user-specific path.
4. If the shortcut is valid, do not touch it. If it is missing or broken, run `scripts/build-release.ps1` to create or repair it.
5. Never delete or bypass the build script or these rules. If the script is missing, recreate it according to these rules.
6. In every code-changing task, report whether the script ran, its result, and whether the shortcut was untouched or repaired.
7. The Windows desktop shortcut is named `Miqat` and is found through the Windows Desktop API. It targets `%LOCALAPPDATA%\Programs\Miqat-Dev\Miqat.exe`, with Start in set to that stable folder. `scripts/build-release.ps1` creates, checks, and repairs it.
8. Scope changes tightly: do not alter unrelated prayer calculation, timezone, clock, countdown, Qibla, scheduling, navigation, or theme code.
