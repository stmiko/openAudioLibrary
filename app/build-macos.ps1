# Builds the macOS app on a Mac over SSH. The script copies the versioned and new files under
# app/ to the Mac, runs build-macos-remote.sh there and fetches the zipped app into
# app\builds\macos. Apple's SDK license allows building only on Apple hardware, so the Mac
# does the build.
#
# Before the first run, sign in once by hand (`ssh <user>@<host>`) to confirm the host key,
# and add the public part of the build key to ~/.ssh/authorized_keys on the Mac. The script
# runs SSH with BatchMode and never asks for a password, so the build key has none.
#
# -Version builds exactly that version; build.ps1 passes the version of its Windows build.
# Without it the build takes the next number of the shared Windows and macOS numbering.
# -CheckConnection only checks that the Mac can be reached.
param(
    [Parameter(Mandatory = $true)][string]$Mac,
    [Parameter(Mandatory = $true)][string]$BundleId,
    [string]$IdentityFile = (Join-Path $env:USERPROFILE '.ssh\id_ed25519_macbuild'),
    [string]$Version,
    [switch]$CheckConnection
)

$ErrorActionPreference = 'Stop'

function Invoke-Native {
    param([string]$Label, [scriptblock]$Command)
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "$Label fehlgeschlagen (Exit-Code $LASTEXITCODE)." }
}

# Apple allows letters, digits, hyphen and period in CFBundleIdentifier.
if ($BundleId -notmatch '^[A-Za-z0-9.-]+$') {
    throw "Bundle-ID '$BundleId' enthaelt unzulaessige Zeichen (erlaubt: A-Z, a-z, 0-9, '-', '.')."
}
if ($Mac -notmatch '^[A-Za-z0-9._-]+@[A-Za-z0-9._-]+$') {
    throw "Mac '$Mac' ist nicht im Format benutzer@rechner."
}

if (-not (Test-Path -LiteralPath $IdentityFile -PathType Leaf)) {
    throw "SSH-Schluessel fuer den Mac-Bau nicht gefunden: $IdentityFile"
}
# IdentitiesOnly keeps SSH from offering other keys, which may need a passphrase.
$sshOptions = @('-i', $IdentityFile, '-o', 'IdentitiesOnly=yes', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=15')
$root = (& git -C $PSScriptRoot rev-parse --show-toplevel)
if ($LASTEXITCODE -ne 0) { throw 'Git-Wurzel nicht gefunden.' }
if ($CheckConnection) {
    Write-Host "Pruefe Verbindung zu $Mac ..."
    Invoke-Native 'SSH-Verbindung' { ssh @sshOptions $Mac 'uname -sm' }
    exit 0
}
# Windows and macOS share one numbering (build-version.ps1): the next build gets the highest
# number of both plus one, at most $MaxPatch. Cargo.toml keeps the release version.
. (Join-Path $PSScriptRoot 'build-version.ps1')
$destination = Join-Path $PSScriptRoot 'builds\macos'
if ([string]::IsNullOrEmpty($Version)) {
    $version = (Get-NextBuildVersion -ManifestPath (Join-Path $PSScriptRoot 'Cargo.toml') -OutputDir (Join-Path $PSScriptRoot 'builds')).Version
} elseif ($Version -match '^\d+\.\d+\.\d+$') {
    $version = $Version
} else {
    throw "Version '$Version' ist nicht im Format x.y.z."
}
Write-Host "Version des Mac-Baus: $version"
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("oal-macos-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
$total = [System.Diagnostics.Stopwatch]::StartNew()

try {
    Write-Host "Pruefe Verbindung zu $Mac ..."
    Invoke-Native 'SSH-Verbindung' { ssh @sshOptions $Mac 'uname -sm' }

    Write-Host 'Packe Quellen ...'
    $files = & git -C $root ls-files --cached --others --exclude-standard -- app
    if ($LASTEXITCODE -ne 0) { throw 'Dateiliste konnte nicht erstellt werden.' }
    # Deleted but not yet committed files are still listed by --cached.
    $files = @($files | Where-Object { Test-Path -LiteralPath (Join-Path $root $_) -PathType Leaf })
    $list = Join-Path $work 'files.txt'
    # tar reads the list byte by byte; a BOM would become part of the first name.
    [System.IO.File]::WriteAllLines($list, [string[]]$files, (New-Object System.Text.UTF8Encoding($false)))
    $archive = Join-Path $work 'src.tar'
    Invoke-Native 'tar' { tar -cf $archive -C $root -T $list }
    Write-Host ("  {0} Dateien, {1:N1} MB" -f $files.Count, ((Get-Item $archive).Length / 1MB))

    Write-Host 'Uebertrage Quellen ...'
    Invoke-Native 'Vorbereitung auf dem Mac' { ssh @sshOptions $Mac 'mkdir -p openAudioLibrary-build' }
    Invoke-Native 'scp' { scp @sshOptions $archive "${Mac}:openAudioLibrary-build/src.tar" }

    Write-Host 'Baue auf dem Mac ...'
    $remote = 'cd openAudioLibrary-build && rm -rf src && mkdir src && tar -xf src.tar -C src && rm src.tar && ' +
        "CARGO_TARGET_DIR=`"`$HOME/openAudioLibrary-build/target`" bash src/app/build-macos-remote.sh '$BundleId' '$version'"
    Invoke-Native 'Bau auf dem Mac' { ssh @sshOptions $Mac $remote }

    Write-Host 'Hole die App ...'
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    Invoke-Native 'scp' { scp @sshOptions "${Mac}:openAudioLibrary-build/target/macos/*.zip" $destination }
    Get-ChildItem -LiteralPath $destination -Filter '*.zip' |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1 |
        ForEach-Object { Write-Host ("Archiv: {0} ({1:N1} MB)" -f $_.FullName, ($_.Length / 1MB)) }
    Write-Host "Die App liegt auf dem Mac unter ~/openAudioLibrary-build/target/macos/openAudioLibrary.app"
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
    Write-Host ('Gesamtdauer: {0:N1} s' -f $total.Elapsed.TotalSeconds)
}
