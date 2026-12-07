# Traegt vor einem Release die Version der zuletzt gebauten EXE in
# Cargo.toml und Cargo.lock ein. build.ps1 laesst beide Dateien unveraendert
# und zaehlt die Build-Nummer nur in builds\ hoch; ohne diesen Schritt haetten
# Commit, Tag und GitHub-Build die alte Version.
# Aufruf aus git_deploy.sh vor dem Vormerken der Aenderungen.

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'build-version.ps1')

try {
    $manifestPath = Join-Path $PSScriptRoot 'Cargo.toml'
    $lockPath = Join-Path $PSScriptRoot 'Cargo.lock'
    $current = Get-PackageVersion -ManifestPath $manifestPath
    $oldVersion = '{0}.{1}' -f $current.Prefix, $current.Patch
    if ($HoldPackageVersion) {
        Write-Host "Release-Version bleibt $oldVersion (festgehalten in build-version.ps1)."
        exit 0
    }
    $highest = Get-HighestBuildPatch -OutputDir (Join-Path $PSScriptRoot 'builds') -Prefix $current.Prefix -MinPatch $current.Patch
    if ($null -eq $highest -or $highest -eq $current.Patch) {
        Write-Host "Release-Version bleibt $oldVersion."
        exit 0
    }
    $newVersion = '{0}.{1}' -f $current.Prefix, $highest

    # Beide Dateien zusammen, weil package.ps1 mit --locked baut. Die
    # Zeilenenden bleiben erhalten.
    $manifest = [System.IO.File]::ReadAllText($manifestPath)
    $lock = [System.IO.File]::ReadAllText($lockPath)
    $manifestPattern = '(?ms)(^\[package\][^\r\n]*\r?\n(?:(?!^\[).)*?^version[ \t]*=[ \t]*")' + [regex]::Escape($oldVersion) + '(")'
    $lockPattern = '(?m)^(name = "openAudioLibrary"\r?\nversion = ")' + [regex]::Escape($oldVersion) + '(")'
    if ([regex]::Matches($manifest, $manifestPattern).Count -ne 1) {
        throw "Cargo.toml enthaelt die Version $oldVersion in [package] nicht genau einmal."
    }
    if ([regex]::Matches($lock, $lockPattern).Count -ne 1) {
        throw "Cargo.lock enthaelt openAudioLibrary $oldVersion nicht genau einmal."
    }
    $utf8 = [System.Text.UTF8Encoding]::new($false)
    [System.IO.File]::WriteAllText($manifestPath, [regex]::Replace($manifest, $manifestPattern, '${1}' + $newVersion + '${2}'), $utf8)
    [System.IO.File]::WriteAllText($lockPath, [regex]::Replace($lock, $lockPattern, '${1}' + $newVersion + '${2}'), $utf8)
    Write-Host "Release-Version $oldVersion -> $newVersion (zuletzt gebaute EXE)."
} catch {
    [Console]::Error.WriteLine("Release-Version nicht gesetzt: $($_.Exception.Message)")
    exit 1
}
