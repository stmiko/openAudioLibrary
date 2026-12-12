# -OhnePruefung skips check.ps1 for quick local builds. Always run checks before distributing
# the executable.
param([switch]$OhnePruefung)

$ErrorActionPreference = 'Stop'
$buildLock = $null
$buildTime = [System.Diagnostics.Stopwatch]::StartNew()

function Close-AppInstances {
    param([string]$AppRoot)

    $buildDir = [System.IO.Path]::GetFullPath((Join-Path $AppRoot 'builds'))
    $debugExe = [System.IO.Path]::GetFullPath((Join-Path $AppRoot 'target\debug\openAudioLibrary.exe'))
    $releaseExe = [System.IO.Path]::GetFullPath((Join-Path $AppRoot 'target\release\openAudioLibrary.exe'))
    $candidates = Get-Process | Where-Object {
        $_.ProcessName -match '^openAudioLibrary(-v\d+\.\d+\.\d+)?$'
    }
    foreach ($process in $candidates) {
        $path = $process.Path
        if ([string]::IsNullOrEmpty($path)) {
            throw "Pfad von Prozess $($process.Id) kann nicht geprueft werden; Build abgebrochen."
        }
        $fullPath = [System.IO.Path]::GetFullPath($path)
        $isVersioned = [string]::Equals(
            [System.IO.Path]::GetDirectoryName($fullPath), $buildDir,
            [System.StringComparison]::OrdinalIgnoreCase
        ) -and [System.IO.Path]::GetFileName($fullPath) -match '^openAudioLibrary-v\d+\.\d+\.\d+\.exe$'
        if (-not $isVersioned -and
            -not [string]::Equals($fullPath, $debugExe, [System.StringComparison]::OrdinalIgnoreCase) -and
            -not [string]::Equals($fullPath, $releaseExe, [System.StringComparison]::OrdinalIgnoreCase)) {
            continue
        }
        Write-Host "Schliesse App-Prozess $($process.Id) ..."
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        while (-not $process.HasExited -and [DateTime]::UtcNow -lt $deadline) {
            if (-not $process.CloseMainWindow()) {
                if (-not $process.HasExited) {
                    throw "App-Prozess $($process.Id) hat kein schliessbares Hauptfenster; Build abgebrochen."
                }
                break
            }
            if ($process.WaitForExit(2000)) {
                break
            }
            $process.Refresh()
        }
        if (-not $process.HasExited) {
            throw "App-Prozess $($process.Id) wurde nicht rechtzeitig geschlossen; Build abgebrochen."
        }
    }
}

try {
    if (-not (Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue)) {
        throw 'Cargo wurde nicht gefunden. Installiere Rust und stelle sicher, dass cargo im PATH liegt.'
    }

    $manifestPath = Join-Path $PSScriptRoot 'Cargo.toml'
    $targetDir = Join-Path $PSScriptRoot 'target'
    $outputDir = Join-Path $PSScriptRoot 'builds'
    New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
    $buildLock = [System.IO.File]::Open(
        (Join-Path $targetDir 'versioned-build.lock'),
        [System.IO.FileMode]::OpenOrCreate,
        [System.IO.FileAccess]::Write,
        [System.IO.FileShare]::None
    )
    # Cargo.toml keeps the last release version until git_deploy.sh runs
    # set-release-version.ps1. Each build increments the highest patch number in builds\ up
    # to $maxPatch and replaces the last build at that limit. Only the release build receives
    # OPEN_AUDIO_LIBRARY_VERSION. On 2026-12-07, editing Cargo.toml forced full rebuilds for
    # Clippy (13 vs 2.7 s), tests (12.9 vs 7.9 s) and release (17.5 vs 1.5 s).
    . (Join-Path $PSScriptRoot 'build-version.ps1')
    $maxPatch = 199
    $current = Get-PackageVersion -ManifestPath $manifestPath
    $patch = $current.Patch
    $prefix = $current.Prefix
    $highest = Get-HighestBuildPatch -OutputDir $outputDir -Prefix $prefix -MinPatch $patch
    $newPatch = $patch
    # $HoldPackageVersion is available in build-version.ps1.
    if ($HoldPackageVersion) {
        Write-Host "Version bleibt $prefix.$patch bis nach dem Release; der Bau ersetzt dessen Build-Datei."
    } else {
        if ($null -ne $highest) {
            $newPatch = [Math]::Min($highest + 1, $maxPatch)
        }
        if ($highest -eq $maxPatch) {
            Write-Host "Obergrenze $prefix.$maxPatch erreicht; der Bau ersetzt diese Build-Datei bis zum naechsten Release."
        }
    }
    $newVersion = "$prefix.$newPatch"
    $outputPath = Join-Path $outputDir "openAudioLibrary-v$newVersion.exe"

    if ($OhnePruefung) {
        Write-Host 'Codepruefung uebersprungen (-OhnePruefung); die EXE ist ungeprueft.'
    } else {
        & powershell.exe -NoProfile -File (Join-Path $PSScriptRoot 'check.ps1')
        if ($LASTEXITCODE -ne 0) {
            throw 'Codepruefung fehlgeschlagen; Build und Versionsvergabe abgebrochen.'
        }
    }

    $closeTime = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        Close-AppInstances -AppRoot $PSScriptRoot
    } finally {
        Write-Host ('App-Instanzen schliessen: {0:N2} s' -f $closeTime.Elapsed.TotalSeconds)
    }

    if (Test-Path -LiteralPath $outputPath) {
        Remove-Item -LiteralPath $outputPath
    }
    Write-Host "Baue Version $newVersion (Cargo.toml: $prefix.$patch) ..."

    # Incremental compilation of the app alone cuts local release builds after small changes
    # from about 20 seconds to a few seconds.
    $previousVersion = $env:OPEN_AUDIO_LIBRARY_VERSION
    $env:OPEN_AUDIO_LIBRARY_VERSION = $newVersion
    try {
        & powershell.exe -NoProfile -File (Join-Path $PSScriptRoot 'package.ps1') -OutputPath $outputPath -Incremental
    } finally {
        $env:OPEN_AUDIO_LIBRARY_VERSION = $previousVersion
    }
    if ($LASTEXITCODE -ne 0) {
        throw "Release-Bau fehlgeschlagen."
    }
} catch {
    [Console]::Error.WriteLine("Build-Fehler: $($_.Exception.Message)")
    exit 1
} finally {
    if ($null -ne $buildLock) {
        $buildLock.Dispose()
    }
    Write-Host ('Build gesamt: {0:N2} s' -f $buildTime.Elapsed.TotalSeconds)
}
