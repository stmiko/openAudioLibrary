# Baut die Release-EXE und legt sie unter -OutputPath ab. Die Version in
# Cargo.toml bleibt unveraendert, laufende App-Instanzen bleiben offen.
# Ohne -OutputPath entsteht dist\openAudioLibrary-v<Version>.exe.
param(
    [string]$OutputPath,
    # Nur die App inkrementell uebersetzen (lokaler Build).
    [switch]$Incremental
)

$ErrorActionPreference = 'Stop'

$manifestPath = Join-Path $PSScriptRoot 'Cargo.toml'
$targetDir = Join-Path $PSScriptRoot 'target'
if (-not $OutputPath) {
    $manifest = [System.IO.File]::ReadAllText($manifestPath)
    $version = [regex]::Match($manifest, '(?m)^version[ \t]*=[ \t]*"(\d+\.\d+\.\d+)"')
    if (-not $version.Success) {
        throw 'In Cargo.toml wurde keine Version im Format MAJOR.MINOR.PATCH gefunden.'
    }
    $OutputPath = Join-Path $PSScriptRoot "dist\openAudioLibrary-v$($version.Groups[1].Value).exe"
}
if (Test-Path -LiteralPath $OutputPath) {
    throw "Die Build-Datei existiert bereits: $OutputPath"
}

$previousRustFlags = $env:RUSTFLAGS
$previousIncremental = $env:CARGO_PROFILE_RELEASE_INCREMENTAL
$previousCFlags = $env:CFLAGS
$releaseTime = [System.Diagnostics.Stopwatch]::StartNew()
try {
    if ($Incremental) {
        $env:CARGO_PROFILE_RELEASE_INCREMENTAL = 'true'
    }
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
    # C-Bibliotheken wie libopus legen ihre Quellpfade ueber __FILE__ ab
    # (Meldungen der Laufzeitpruefungen). /pathmap schreibt das
    # Cargo-Verzeichnis dort ebenso um; MSVC verlangt dafuer
    # /experimental:deterministic.
    $env:CFLAGS = @(
        $previousCFlags,
        '/experimental:deterministic',
        "/pathmap:$cargoHome=cargo"
    ) -join ' '
    & cargo build --release --locked --manifest-path $manifestPath --target-dir $targetDir
} finally {
    $env:RUSTFLAGS = $previousRustFlags
    $env:CARGO_PROFILE_RELEASE_INCREMENTAL = $previousIncremental
    $env:CFLAGS = $previousCFlags
    Write-Host ('Cargo-Release: {0:N2} s' -f $releaseTime.Elapsed.TotalSeconds)
}
if ($LASTEXITCODE -ne 0) {
    throw "Cargo-Build fehlgeschlagen (Exitcode $LASTEXITCODE)."
}

$executable = Join-Path $targetDir 'release\openAudioLibrary.exe'
if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) {
    throw "Die erwartete ausfuehrbare Datei fehlt: $executable"
}
New-Item -ItemType Directory -Path (Split-Path -Parent $OutputPath) -Force | Out-Null
[System.IO.File]::Copy($executable, $OutputPath, $false)
Write-Host "Build erfolgreich: $OutputPath"
