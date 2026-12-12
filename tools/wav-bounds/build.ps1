# Increases the patch version in Cargo.toml, builds the program and stores it as
# tools\wav-bounds-v<Version>.exe (one level above this folder). An existing file of the same
# version is not overwritten. After a successful build, older versions in tools\ are deleted.
$ErrorActionPreference = 'Stop'

try {
    $manifestPath = Join-Path $PSScriptRoot 'Cargo.toml'
    $toolsDir = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
    $manifest = [System.IO.File]::ReadAllText($manifestPath)
    $version = [regex]::Match($manifest, '(?m)^version[ \t]*=[ \t]*"(\d+)\.(\d+)\.(\d+)"')
    if (-not $version.Success) {
        throw 'In Cargo.toml wurde keine Version im Format MAJOR.MINOR.PATCH gefunden.'
    }
    $newPatch = [int]$version.Groups[3].Value + 1
    $newVersion = '{0}.{1}.{2}' -f $version.Groups[1].Value, $version.Groups[2].Value, $newPatch
    $built = Join-Path $PSScriptRoot 'target\release\wav-bounds.exe'
    $outputName = "wav-bounds-v$newVersion.exe"
    $output = Join-Path $toolsDir $outputName
    if (Test-Path -LiteralPath $output) {
        throw "Die Datei existiert bereits: $output"
    }

    $patch = $version.Groups[3]
    $updated = $manifest.Remove($patch.Index, $patch.Length).Insert($patch.Index, [string]$newPatch)
    [System.IO.File]::WriteAllText($manifestPath, $updated, [System.Text.UTF8Encoding]::new($false))
    Write-Host "Baue Version $newVersion ..."

    # Link the C runtime statically and remap source paths to keep usernames and local
    # folders out of the executable.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
    $previousRustFlags = $env:RUSTFLAGS
    try {
        $env:RUSTFLAGS = @(
            $previousRustFlags,
            '-Dwarnings',
            '-C target-feature=+crt-static',
            "--remap-path-prefix=$PSScriptRoot=src",
            "--remap-path-prefix=$cargoHome=cargo",
            "--remap-path-prefix=$rustupHome=rustup",
            '-C link-arg=/PDBALTPATH:%_PDB%'
        ) -join ' '
        & cargo build --release --manifest-path $manifestPath
    } finally {
        $env:RUSTFLAGS = $previousRustFlags
    }
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo-Build fehlgeschlagen. Die Version $newVersion bleibt reserviert."
    }

    New-Item -ItemType Directory -Path $toolsDir -Force | Out-Null
    [System.IO.File]::Copy($built, $output, $false)
    Write-Host "Abgelegt: $output"

    # Remove older versions. Only files whose name corresponds exactly to the pattern; the
    # former second file wav-bounds-ui-v*.exe belongs to it. An old version currently running
    # cannot be deleted and remains.
    foreach ($file in Get-ChildItem -LiteralPath $toolsDir -File) {
        if ($file.Name -ne $outputName -and $file.Name -match '^wav-bounds(-ui)?-v\d+\.\d+\.\d+\.exe$') {
            try {
                Remove-Item -LiteralPath $file.FullName -ErrorAction Stop
                Write-Host "Alte Version geloescht: $($file.Name)"
            } catch {
                Write-Warning "Nicht geloescht (vermutlich noch geoeffnet): $($file.Name)"
            }
        }
    }
} catch {
    [Console]::Error.WriteLine("Build-Fehler: $($_.Exception.Message)")
    exit 1
}
