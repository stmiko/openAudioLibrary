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
    $manifest = [System.IO.File]::ReadAllText($manifestPath)
    $package = [regex]::Match($manifest, '(?ms)^\[package\][^\r\n]*\r?\n.*?(?=^\[|\z)')
    if (-not $package.Success) {
        throw 'Der Abschnitt [package] fehlt in Cargo.toml.'
    }

    $version = [regex]::Match($package.Value, '(?m)^version[ \t]*=[ \t]*"(\d+)\.(\d+)\.(\d+)"')
    if (-not $version.Success) {
        throw 'In [package] wurde keine Version im Format MAJOR.MINOR.PATCH gefunden.'
    }

    $patch = [int]::Parse($version.Groups[3].Value)
    if ($patch -eq [int]::MaxValue) {
        throw 'Die Patch-Version kann nicht weiter erhoeht werden.'
    }
    $newVersion = '{0}.{1}.{2}' -f $version.Groups[1].Value, $version.Groups[2].Value, ($patch + 1)
    $outputPath = Join-Path $outputDir "openAudioLibrary-v$newVersion.exe"
    if (Test-Path -LiteralPath $outputPath) {
        throw "Die Build-Datei existiert bereits: $outputPath"
    }

    & powershell.exe -NoProfile -File (Join-Path $PSScriptRoot 'check.ps1')
    if ($LASTEXITCODE -ne 0) {
        throw 'Codepruefung fehlgeschlagen; Build und Versionsvergabe abgebrochen.'
    }

    $closeTime = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        Close-AppInstances -AppRoot $PSScriptRoot
    } finally {
        Write-Host ('App-Instanzen schliessen: {0:N2} s' -f $closeTime.Elapsed.TotalSeconds)
    }

    $patchStart = $package.Index + $version.Groups[3].Index
    $updated = $manifest.Remove($patchStart, $version.Groups[3].Length).Insert($patchStart, ($patch + 1).ToString())
    [System.IO.File]::WriteAllText($manifestPath, $updated, [System.Text.UTF8Encoding]::new($false))
    # Cargo.lock enthaelt die Version der App selbst. Nur dieser Eintrag wird
    # nachgezogen; der Release-Bau mit --locked verlangt eine passende Datei.
    & cargo update --workspace --offline --manifest-path $manifestPath
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo.lock konnte nicht auf Version $newVersion gebracht werden. Die Version bleibt reserviert."
    }
    Write-Host "Baue Version $newVersion ..."

    # Lokal wird nur die App inkrementell uebersetzt; das verkuerzt einen
    # Release-Bau nach kleinen Aenderungen von etwa 20 s auf wenige Sekunden.
    & powershell.exe -NoProfile -File (Join-Path $PSScriptRoot 'package.ps1') -OutputPath $outputPath -Incremental
    if ($LASTEXITCODE -ne 0) {
        throw "Release-Bau fehlgeschlagen. Die Version $newVersion bleibt reserviert."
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
