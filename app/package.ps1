# Build the release EXE and drop it under -OutputPath. The version in Cargo.toml remains
# unchanged, running app instances remain open. Without -OutputPath,
# dist\openAudioLibrary-v<Version>.exe is created.
param(
    [string]$OutputPath,
    # Enable incremental compilation only for the app in local builds.
    [switch]$Incremental
)

$ErrorActionPreference = 'Stop'

# Cargo recompiles all packages when RUSTFLAGS changes. Normalize the project path because
# even the drive letter case can differ between VS Code and the console.
$projectRoot = $PSScriptRoot
if ($projectRoot -match '^[a-z]:') {
    $projectRoot = $projectRoot.Substring(0, 1).ToUpperInvariant() + $projectRoot.Substring(1)
}
$manifestPath = Join-Path $projectRoot 'Cargo.toml'
$targetDir = Join-Path $projectRoot 'target'
if (-not $OutputPath) {
    # A build number from build.ps1 (OPEN_AUDIO_LIBRARY_VERSION) is used, otherwise the
    # version from Cargo.toml applies.
    $versionText = $env:OPEN_AUDIO_LIBRARY_VERSION
    if (-not $versionText) {
        $manifest = [System.IO.File]::ReadAllText($manifestPath)
        $version = [regex]::Match($manifest, '(?m)^version[ \t]*=[ \t]*"(\d+\.\d+\.\d+)"')
        if (-not $version.Success) {
            throw 'In Cargo.toml wurde keine Version im Format MAJOR.MINOR.PATCH gefunden.'
        }
        $versionText = $version.Groups[1].Value
    }
    $OutputPath = Join-Path $projectRoot "dist\openAudioLibrary-v$versionText.exe"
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
    # The C runtime is firmly integrated so that the EXE runs without Visual C++
    # redistributable. Rust stores source paths in the EXE (panic messages, debuginfo);
    # project folders, cargo and rustup directories are therefore rewritten to neutral names
    # so that no user name is in the transferred file. The linker only saves the file name
    # from the PDB.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
    $env:RUSTFLAGS = @(
        $previousRustFlags,
        '-Dwarnings',
        '-C target-feature=+crt-static',
        "--remap-path-prefix=$projectRoot=src",
        "--remap-path-prefix=$cargoHome=cargo",
        "--remap-path-prefix=$rustupHome=rustup",
        '-C link-arg=/PDBALTPATH:%_PDB%'
    ) -join ' '
    # C libraries such as libopus store their source paths via __FILE__ (messages of the
    # runtime exams). /pathmap rewrites the cargo directory there as well; MSVC requires
    # /experimental:deterministic for this.
    $env:CFLAGS = @(
        $previousCFlags,
        '/experimental:deterministic',
        "/pathmap:$cargoHome=cargo"
    ) -join ' '
    # rustup selects the toolchain from rust-toolchain.toml only by the current folder, not
    # by --manifest-path.
    Push-Location -LiteralPath $projectRoot
    try {
        & cargo build --release --locked --manifest-path $manifestPath --target-dir $targetDir
    } finally {
        Pop-Location
    }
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
