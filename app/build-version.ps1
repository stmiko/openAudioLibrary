# Shared functions sourced by build.ps1, build-macos.ps1 and set-release-version.ps1.

# With $true, build.ps1 replaces the build for the version in Cargo.toml and
# set-release-version.ps1 leaves it unchanged. With $false, each build increments the patch
# number. Set this to $true before a release and back to $false afterwards.
$HoldPackageVersion = $false

# Upper limit of the patch number of a build, the same for Windows and macOS. At the limit a
# build keeps that number and replaces its build file until the next release.
$MaxPatch = 99

# Read the version from the [package] section of Cargo.toml.
function Get-PackageVersion {
    param([string]$ManifestPath)

    $manifest = [System.IO.File]::ReadAllText($ManifestPath)
    $package = [regex]::Match($manifest, '(?ms)^\[package\][^\r\n]*\r?\n.*?(?=^\[|\z)')
    if (-not $package.Success) {
        throw 'The [package] section is missing in Cargo.toml.'
    }
    $version = [regex]::Match($package.Value, '(?m)^version[ \t]*=[ \t]*"(\d+)\.(\d+)\.(\d+)"')
    if (-not $version.Success) {
        throw 'No version in the format MAJOR.MINOR.PATCH was found in [package].'
    }
    [pscustomobject]@{
        Prefix = '{0}.{1}' -f $version.Groups[1].Value, $version.Groups[2].Value
        Patch = [int]::Parse($version.Groups[3].Value)
    }
}

# Highest patch number n >= $MinPatch among the Windows builds
# (<OutputDir>\openAudioLibrary-v<Prefix>.<n>.exe) and the macOS builds
# (<OutputDir>\macos\openAudioLibrary-macos-<arch>-v<Prefix>.<n>.zip), or $null if none
# match. Both systems share one numbering, so the same state carries the same number.
function Get-HighestBuildPatch {
    param([string]$OutputDir, [string]$Prefix, [int]$MinPatch)

    $escaped = [regex]::Escape($Prefix)
    $sources = @(
        @{ Dir = $OutputDir; Pattern = '^openAudioLibrary-v' + $escaped + '\.(\d+)\.exe$' },
        @{ Dir = (Join-Path $OutputDir 'macos'); Pattern = '^openAudioLibrary-macos-[A-Za-z0-9_]+-v' + $escaped + '\.(\d+)\.zip$' }
    )
    $patches = @(
        foreach ($source in $sources) {
            Get-ChildItem -LiteralPath $source.Dir -File -ErrorAction SilentlyContinue |
                ForEach-Object {
                    $built = [regex]::Match($_.Name, $source.Pattern)
                    if ($built.Success) { [int]::Parse($built.Groups[1].Value) }
                } |
                Where-Object { $_ -ge $MinPatch }
        }
    )
    if ($patches.Count -eq 0) {
        return $null
    }
    [int]($patches | Measure-Object -Maximum).Maximum
}

# Version of the next build: the highest Windows or macOS build plus one, at most $MaxPatch;
# with $HoldPackageVersion the version from Cargo.toml.
function Get-NextBuildVersion {
    param([string]$ManifestPath, [string]$OutputDir)

    $current = Get-PackageVersion -ManifestPath $ManifestPath
    $highest = Get-HighestBuildPatch -OutputDir $OutputDir -Prefix $current.Prefix -MinPatch $current.Patch
    $patch = $current.Patch
    if (-not $HoldPackageVersion -and $null -ne $highest) {
        $patch = [Math]::Min($highest + 1, $MaxPatch)
    }
    [pscustomobject]@{
        Version = '{0}.{1}' -f $current.Prefix, $patch
        Package = '{0}.{1}' -f $current.Prefix, $current.Patch
        AtLimit = $highest -eq $MaxPatch
    }
}
