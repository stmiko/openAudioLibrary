$ErrorActionPreference = 'Stop'
$buildLock = $null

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

    Close-AppInstances -AppRoot $PSScriptRoot

    $patchStart = $package.Index + $version.Groups[3].Index
    $updated = $manifest.Remove($patchStart, $version.Groups[3].Length).Insert($patchStart, ($patch + 1).ToString())
    [System.IO.File]::WriteAllText($manifestPath, $updated, [System.Text.UTF8Encoding]::new($false))
    Write-Host "Baue Version $newVersion ..."

    $previousRustFlags = $env:RUSTFLAGS
    try {
        # Die C-Laufzeit wird fest eingebunden, damit die EXE ohne
        # Visual-C++-Redistributable laeuft. Rust legt Quellpfade in der EXE
        # ab (Panic-Meldungen, Debuginfo); Projektordner, Cargo- und
        # Rustup-Verzeichnis werden deshalb auf neutrale Namen umgeschrieben,
        # damit kein Benutzername in der weitergegebenen Datei steht. Der
        # Linker speichert von der PDB nur den Dateinamen.
        $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
        $rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
        $env:RUSTFLAGS = @(
            $previousRustFlags,
            '-Dwarnings',
            '-C target-feature=+crt-static',
            "--remap-path-prefix=$PSScriptRoot=src",
            "--remap-path-prefix=$cargoHome=cargo",
            "--remap-path-prefix=$rustupHome=rustup",
            '-C link-arg=/PDBALTPATH:%_PDB%'
        ) -join ' '
        & cargo build --release --manifest-path $manifestPath --target-dir $targetDir
    } finally {
        $env:RUSTFLAGS = $previousRustFlags
    }
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo-Build fehlgeschlagen (Exitcode $LASTEXITCODE). Die Version $newVersion bleibt reserviert."
    }

    $executable = Join-Path $targetDir 'release\openAudioLibrary.exe'
    if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) {
        throw "Die erwartete ausfuehrbare Datei fehlt: $executable"
    }
    New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
    [System.IO.File]::Copy($executable, $outputPath, $false)
    Write-Host "Build erfolgreich: $outputPath"
} catch {
    [Console]::Error.WriteLine("Build-Fehler: $($_.Exception.Message)")
    exit 1
} finally {
    if ($null -ne $buildLock) {
        $buildLock.Dispose()
    }
}
