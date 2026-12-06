# -Full fuehrt cargo audit und cargo deny immer aus. Ohne den Schalter laufen
# sie nur, wenn sich Cargo.lock, deny.toml oder dieses Skript seit dem letzten
# erfolgreichen Lauf geaendert haben.
param([switch]$Full)

$ErrorActionPreference = 'Stop'
$checksTime = [System.Diagnostics.Stopwatch]::StartNew()
$stepTime = [System.Diagnostics.Stopwatch]::new()

function Write-CheckDuration($Label) {
    Write-Host ('  {0}: {1:N2} s' -f $Label, $stepTime.Elapsed.TotalSeconds)
    $stepTime.Reset()
}

try {
    foreach ($tool in @('cargo', 'node', 'cargo-audit', 'cargo-deny')) {
        if (-not (Get-Command $tool -CommandType Application -ErrorAction SilentlyContinue)) {
            throw "$tool wurde nicht gefunden. Bitte installieren und zum PATH hinzufuegen."
        }
    }

    $manifest = Join-Path $PSScriptRoot 'Cargo.toml'
    $roots = @($PSScriptRoot, (Join-Path $PSScriptRoot 'src'), (Join-Path $PSScriptRoot 'tests'))
    $files = foreach ($root in $roots) {
        if (Test-Path -LiteralPath $root -PathType Container) {
            if ($root -eq $PSScriptRoot) {
                Get-ChildItem -LiteralPath $root -File
            } else {
                Get-ChildItem -LiteralPath $root -File -Recurse
            }
        }
    }

    Write-Host 'Pruefe PowerShell-Syntax ...'
    $stepTime.Restart()
    foreach ($file in $files | Where-Object { $_.Extension -eq '.ps1' }) {
        $tokens = $null
        $errors = $null
        [System.Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$tokens, [ref]$errors) | Out-Null
        if ($errors.Count -gt 0) {
            throw "PowerShell-Syntaxfehler in $($file.FullName): $($errors -join '; ')"
        }
    }

    Write-CheckDuration 'PowerShell-Syntax'
    Write-Host 'Pruefe JavaScript-Syntax ...'
    $stepTime.Restart()
    foreach ($file in $files | Where-Object { $_.Extension -in @('.js', '.mjs', '.cjs') }) {
        & node --check $file.FullName
        if ($LASTEXITCODE -ne 0) {
            throw "JavaScript-Syntaxpruefung fehlgeschlagen: $($file.FullName)"
        }
    }

    Write-CheckDuration 'JavaScript-Syntax'
    Write-Host 'Pruefe Rust-Formatierung ...'
    $stepTime.Restart()
    & cargo fmt --manifest-path $manifest --check
    if ($LASTEXITCODE -ne 0) { throw 'Rust-Formatierungspruefung fehlgeschlagen.' }
    Write-CheckDuration 'Rust-Formatierung'

    Write-Host 'Pruefe Rust-Code mit Clippy ...'
    $stepTime.Restart()
    & cargo clippy --manifest-path $manifest --locked --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Clippy-Pruefung fehlgeschlagen.' }
    Write-CheckDuration 'Clippy'

    Write-Host 'Fuehre Rust-Tests aus ...'
    $stepTime.Restart()
    $previousRustFlags = $env:RUSTFLAGS
    try {
        $env:RUSTFLAGS = "$previousRustFlags -Dwarnings"
        & cargo test --manifest-path $manifest --locked --all-targets
    } finally {
        $env:RUSTFLAGS = $previousRustFlags
    }
    if ($LASTEXITCODE -ne 0) { throw 'Rust-Tests fehlgeschlagen.' }
    Write-CheckDuration 'Rust-Tests'

    Write-Host 'Fuehre JavaScript-Tests aus ...'
    $stepTime.Restart()
    $testDir = Join-Path $PSScriptRoot 'tests'
    if (Test-Path -LiteralPath $testDir -PathType Container) {
        foreach ($file in Get-ChildItem -LiteralPath $testDir -File -Recurse | Where-Object { $_.Name -match '\.test\.(js|mjs|cjs)$' }) {
            & node $file.FullName
            if ($LASTEXITCODE -ne 0) {
                throw "JavaScript-Test fehlgeschlagen: $($file.FullName)"
            }
        }
    }

    Write-CheckDuration 'JavaScript-Tests'

    # Bewertete Warnungen, die den Windows-Build nicht betreffen. Neue
    # Meldungen erscheinen weiterhin; jede Ausnahme hier einzeln begruenden.
    $auditIgnore = @(
        # Nur in Abhaengigkeiten anderer Plattformen, fuer Windows nicht gebaut:
        'RUSTSEC-2025-0057', # fxhash 0.2.1, ungepflegt
        'RUSTSEC-2024-0370', # proc-macro-error 1.0.4, ungepflegt
        'RUSTSEC-2024-0429', # glib 0.18.5
        'RUSTSEC-2026-0097', # rand 0.7.3
        # heapless 0.8.0 ueber flacenc 0.5.1 (neueste Version). flacenc nutzt
        # nur heapless::Vec mit f32/f64/i32/u8, also keine der betroffenen
        # Typen (Deque, IndexMap, SortedLinkedList, Spsc, Pools) und keine
        # Elemente mit eigenem Drop.
        'RUSTSEC-2026-0574', 'RUSTSEC-2026-0575', 'RUSTSEC-2026-0576',
        'RUSTSEC-2026-0577', 'RUSTSEC-2026-0578', 'RUSTSEC-2026-0579',
        'RUSTSEC-2026-0580', 'RUSTSEC-2026-0581', 'RUSTSEC-2026-0582'
    )
    $depsInputs = @('Cargo.lock', 'deny.toml', 'check.ps1') | ForEach-Object {
        (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot $_) -Algorithm SHA256).Hash
    }
    $depsHash = $depsInputs -join ' '
    $depsStamp = Join-Path $PSScriptRoot 'target\checked-dependencies.txt'
    $depsUnchanged = (-not $Full) -and (Test-Path -LiteralPath $depsStamp) -and
        ([System.IO.File]::ReadAllText($depsStamp).Trim() -eq $depsHash)
    if ($depsUnchanged) {
        Write-Host 'cargo audit und cargo deny uebersprungen: Cargo.lock, deny.toml und check.ps1 unveraendert (mit -Full immer ausfuehren).'
    } else {
        $auditArgs = @('audit', '--file', (Join-Path $PSScriptRoot 'Cargo.lock'))
        foreach ($id in $auditIgnore) { $auditArgs += @('--ignore', $id) }
        Write-Host 'Pruefe Abhaengigkeiten auf Sicherheitsmeldungen (cargo audit) ...'
        $stepTime.Restart()
        & cargo @auditArgs
        if ($LASTEXITCODE -ne 0) { throw 'cargo audit meldet Sicherheitsluecken.' }
        Write-CheckDuration 'cargo audit'

        Write-Host 'Pruefe Lizenzen, Herkunft und Pflegezustand (cargo deny) ...'
        $stepTime.Restart()
        & cargo deny --manifest-path $manifest check
        if ($LASTEXITCODE -ne 0) { throw 'cargo deny check fehlgeschlagen.' }
        Write-CheckDuration 'cargo deny'

        New-Item -ItemType Directory -Path (Split-Path -Parent $depsStamp) -Force | Out-Null
        [System.IO.File]::WriteAllText($depsStamp, $depsHash)
    }

    Write-Host 'Codepruefungen erfolgreich abgeschlossen.'
} catch {
    [Console]::Error.WriteLine("Codepruefung fehlgeschlagen: $($_.Exception.Message)")
    exit 1
} finally {
    if ($stepTime.IsRunning) {
        Write-CheckDuration 'Abgebrochene Pruefung'
    }
    Write-Host ('Codepruefungen gesamt: {0:N2} s' -f $checksTime.Elapsed.TotalSeconds)
}
