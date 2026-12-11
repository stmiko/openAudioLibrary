# Gemeinsame Funktionen fuer build.ps1 und set-release-version.ps1.
# Wird per Dot-Sourcing eingebunden.

# Mit $true bleibt die Version aus Cargo.toml stehen: build.ps1 ersetzt dann
# die Build-Datei dieser Version, set-release-version.ps1 aendert nichts.
# Mit $false zaehlt jeder Bau die Patch-Nummer hoch (0.4.1, 0.4.2, ...).
# Bis zum Release 0.4.0 festgehalten, danach wieder auf $false setzen.
$HoldPackageVersion = $true

# Liest die Version aus dem Abschnitt [package] von Cargo.toml.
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

# Hoechste Patch-Nummer der Build-Dateien openAudioLibrary-v<Prefix>.<n>.exe
# in $OutputDir mit n >= $MinPatch; $null, wenn es keine gibt.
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
