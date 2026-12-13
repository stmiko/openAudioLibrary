# Shared functions sourced by build.ps1 and set-release-version.ps1.

# With $true, build.ps1 replaces the build for the version in Cargo.toml and
# set-release-version.ps1 leaves it unchanged. With $false, each build increments the patch
# number. Set this to $true before a release and back to $false afterwards.
$HoldPackageVersion = $false

# Read the version from the [package] section of Cargo.toml.
function Get-PackageVersion {
    param([string]$ManifestPath)

    $manifest = [System.IO.File]::ReadAllText($ManifestPath)
    $package = [regex]::Match($manifest, '(?ms)^\[package\][^\r\n]*\r?\n.*?(?=^\[|\z)')
    if (-not $package.Success) {
        throw 'Der Abschnitt [package] fehlt in Cargo.toml.'
    }
    $version = [regex]::Match($package.Value, '(?m)^version[ \t]*=[ \t]*"(\d+)\.(\d+)\.(\d+)"')
    if (-not $version.Success) {
        throw 'In [package] wurde keine Version im Format MAJOR.MINOR.PATCH gefunden.'
    }
    [pscustomobject]@{
        Prefix = '{0}.{1}' -f $version.Groups[1].Value, $version.Groups[2].Value
        Patch = [int]::Parse($version.Groups[3].Value)
    }
}

# Highest patch number n >= $MinPatch among openAudioLibrary-v<Prefix>.<n>.exe files in
# $OutputDir, or $null if none match.
function Get-HighestBuildPatch {
    param([string]$OutputDir, [string]$Prefix, [int]$MinPatch)

    $pattern = '^openAudioLibrary-v' + [regex]::Escape($Prefix) + '\.(\d+)\.exe$'
    $patches = @(
        Get-ChildItem -LiteralPath $OutputDir -Filter "openAudioLibrary-v$Prefix.*.exe" -File -ErrorAction SilentlyContinue |
            ForEach-Object {
                $built = [regex]::Match($_.Name, $pattern)
                if ($built.Success) { [int]::Parse($built.Groups[1].Value) }
            } |
            Where-Object { $_ -ge $MinPatch }
    )
    if ($patches.Count -eq 0) {
        return $null
    }
    [int]($patches | Measure-Object -Maximum).Maximum
}
