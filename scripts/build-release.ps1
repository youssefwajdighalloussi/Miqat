param(
    [string]$ShortcutName = "Miqat"
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$builtExe = Join-Path $repoRoot "target\release\miqat.exe"
$iconFile = Join-Path $repoRoot "src-tauri\icons\icon.ico"
$stableFolder = Join-Path $env:LOCALAPPDATA "Programs\Miqat-Dev"
$stableExe = Join-Path $stableFolder "Miqat.exe"
$desktopFolder = [Environment]::GetFolderPath("Desktop")
$desktopShortcut = Join-Path $desktopFolder ($ShortcutName + ".lnk")
$buildStartedUtc = [DateTime]::UtcNow

if (Get-Process -Name "miqat" -ErrorAction SilentlyContinue) {
    throw "Miqat is running. Close it before rebuilding and copying the release executable."
}

Push-Location $repoRoot
try {
    & cargo tauri build --no-bundle
    if ($LASTEXITCODE -ne 0) {
        throw "The Tauri release build failed with exit code $LASTEXITCODE."
    }
}
finally {
    Pop-Location
}

if (-not (Test-Path -LiteralPath $builtExe -PathType Leaf)) {
    throw "The built executable was not created at $builtExe"
}
$builtInfo = Get-Item -LiteralPath $builtExe
if ($builtInfo.LastWriteTimeUtc -lt $buildStartedUtc.AddSeconds(-2)) {
    throw "The built executable was not refreshed by this build."
}

New-Item -ItemType Directory -Force -Path $stableFolder | Out-Null
if (Test-Path -LiteralPath $stableExe -PathType Leaf) {
    $stableProcess = Get-Process -Name "Miqat" -ErrorAction SilentlyContinue
    if ($stableProcess) {
        throw "The stable executable is running. Close Miqat before rebuilding."
    }
}

$tempExe = Join-Path $stableFolder ("Miqat.exe.tmp-" + [guid]::NewGuid().ToString("N"))
try {
    Copy-Item -LiteralPath $builtExe -Destination $tempExe -Force
    if (Test-Path -LiteralPath $stableExe -PathType Leaf) {
        $backupExe = $stableExe + ".bak"
        [IO.File]::Replace($tempExe, $stableExe, $backupExe, $true)
        if (Test-Path -LiteralPath $backupExe -PathType Leaf) {
            Remove-Item -LiteralPath $backupExe -Force
        }
    }
    else {
        [IO.File]::Move($tempExe, $stableExe)
    }

    $releaseFolder = Split-Path -Parent $builtExe
    Get-ChildItem -LiteralPath $releaseFolder -File |
        Where-Object { $_.Extension.ToLowerInvariant() -in @(".dll", ".pak", ".dat", ".bin") } |
        ForEach-Object {
            Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $stableFolder $_.Name) -Force
        }
}
finally {
    if (Test-Path -LiteralPath $tempExe -PathType Leaf) {
        Remove-Item -LiteralPath $tempExe -Force
    }
}

$builtHash = (Get-FileHash -LiteralPath $builtExe -Algorithm SHA256).Hash
$stableHash = (Get-FileHash -LiteralPath $stableExe -Algorithm SHA256).Hash
if ($builtHash -ne $stableHash) {
    throw "Stable executable hash mismatch."
}

if (-not (Test-Path -LiteralPath $iconFile -PathType Leaf)) {
    throw "The Miqat icon is missing at $iconFile"
}

$shell = New-Object -ComObject WScript.Shell
$shortcutAction = "untouched"
try {
    $valid = $false
    $shortcut = $null
    $validStableFolder = [IO.Path]::GetFullPath($stableFolder)
    $validStableExe = [IO.Path]::GetFullPath($stableExe)
    $expectedIcon = $validStableExe + ",0"

    if (Test-Path -LiteralPath $desktopShortcut -PathType Leaf) {
        $shortcut = $shell.CreateShortcut($desktopShortcut)
        $valid = [IO.Path]::GetFileNameWithoutExtension($desktopShortcut) -ieq $ShortcutName `
            -and [IO.Path]::GetFullPath($shortcut.TargetPath) -ieq $validStableExe `
            -and [IO.Path]::GetFullPath($shortcut.WorkingDirectory) -ieq $validStableFolder `
            -and $shortcut.IconLocation -ieq $expectedIcon
    }

    if (-not $valid) {
        if ($shortcut) {
            $shortcut.TargetPath = $validStableExe
            $shortcut.WorkingDirectory = $validStableFolder
            $shortcut.IconLocation = $expectedIcon
            $shortcut.Description = "Miqat prayer times"
            $shortcut.Save()
            $shortcutAction = "repaired"
        }
        else {
            $shortcut = $shell.CreateShortcut($desktopShortcut)
            $shortcut.TargetPath = $validStableExe
            $shortcut.WorkingDirectory = $validStableFolder
            $shortcut.IconLocation = $expectedIcon
            $shortcut.Description = "Miqat prayer times"
            $shortcut.Save()
            $shortcutAction = "created"
        }

        $verified = $shell.CreateShortcut($desktopShortcut)
        if ([IO.Path]::GetFullPath($verified.TargetPath) -ine $validStableExe `
                -or [IO.Path]::GetFullPath($verified.WorkingDirectory) -ine $validStableFolder `
                -or $verified.IconLocation -ine $expectedIcon) {
            throw "Shortcut verification failed for $desktopShortcut"
        }
    }
}
finally {
    [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($shell)
}

Write-Host "Built: $builtExe"
Write-Host "Copied: $stableExe"
Write-Host "Stable hash: $stableHash"
Write-Host "Shortcut: $shortcutAction ($desktopShortcut)"
