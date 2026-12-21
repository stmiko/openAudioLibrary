# Performs all code checks, including cargo audit and cargo deny. -Full is still accepted out
# of compatibility and has no effect anymore.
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
            throw "$tool was not found. Please install it and add it to PATH."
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

    Write-Host 'Checking PowerShell syntax ...'
    $stepTime.Restart()
    foreach ($file in $files | Where-Object { $_.Extension -eq '.ps1' }) {
        $tokens = $null
        $errors = $null
        [System.Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$tokens, [ref]$errors) | Out-Null
        if ($errors.Count -gt 0) {
            throw "PowerShell syntax error in $($file.FullName): $($errors -join '; ')"
        }
    }

    Write-CheckDuration 'PowerShell syntax'
    Write-Host 'Checking JavaScript syntax ...'
    $stepTime.Restart()
    foreach ($file in $files | Where-Object { $_.Extension -in @('.js', '.mjs', '.cjs') }) {
        & node --check $file.FullName
        if ($LASTEXITCODE -ne 0) {
            throw "JavaScript syntax check failed: $($file.FullName)"
        }
    }

    Write-CheckDuration 'JavaScript syntax'
    Write-Host 'Checking Rust formatting ...'
    $stepTime.Restart()
    & cargo fmt --manifest-path $manifest --check
    if ($LASTEXITCODE -ne 0) { throw 'Rust formatting check failed.' }
    Write-CheckDuration 'Rust formatting'

    Write-Host 'Checking Rust code with Clippy ...'
    $stepTime.Restart()
    & cargo clippy --manifest-path $manifest --locked --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Clippy check failed.' }
    Write-CheckDuration 'Clippy'

    Write-Host 'Running Rust tests ...'
    $stepTime.Restart()
    $previousRustFlags = $env:RUSTFLAGS
    try {
        $env:RUSTFLAGS = "$previousRustFlags -Dwarnings"
        & cargo test --manifest-path $manifest --locked --all-targets
    } finally {
        $env:RUSTFLAGS = $previousRustFlags
    }
    if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed.' }
    Write-CheckDuration 'Rust tests'

    Write-Host 'Running JavaScript tests ...'
    $stepTime.Restart()
    $testDir = Join-Path $PSScriptRoot 'tests'
    if (Test-Path -LiteralPath $testDir -PathType Container) {
        foreach ($file in Get-ChildItem -LiteralPath $testDir -File -Recurse | Where-Object { $_.Name -match '\.test\.(js|mjs|cjs)$' }) {
            & node $file.FullName
            if ($LASTEXITCODE -ne 0) {
                throw "JavaScript test failed: $($file.FullName)"
            }
        }
    }

    Write-CheckDuration 'JavaScript tests'

    # These reviewed advisories do not affect Windows builds. Explain each exception
    # separately so new advisories remain visible.
    $auditIgnore = @(
        # Dependencies built only on other platforms.
        'RUSTSEC-2025-0057', # fxhash 0.2.1, unmaintained
        'RUSTSEC-2024-0370', # proc-macro-error 1.0.4, unmaintained
        'RUSTSEC-2024-0429', # glib 0.18.5
        'RUSTSEC-2026-0097', # rand 0.7.3
        # flacenc 0.5.1 (latest) uses heapless 0.8.0 only for heapless::Vec with
        # f32/f64/i32/u8. It uses none of the affected types (Deque, IndexMap,
        # SortedLinkedList, Spsc, Pools) or elements with custom Drop implementations.
        'RUSTSEC-2026-0574', 'RUSTSEC-2026-0575', 'RUSTSEC-2026-0576',
        'RUSTSEC-2026-0577', 'RUSTSEC-2026-0578', 'RUSTSEC-2026-0579',
        'RUSTSEC-2026-0580', 'RUSTSEC-2026-0581', 'RUSTSEC-2026-0582'
    )
    # Run cargo audit and cargo deny every time because new advisories can affect unchanged
    # dependencies.
    $auditArgs = @('audit', '--file', (Join-Path $PSScriptRoot 'Cargo.lock'))
    foreach ($id in $auditIgnore) { $auditArgs += @('--ignore', $id) }
    Write-Host 'Checking dependencies for security advisories (cargo audit) ...'
    $stepTime.Restart()
    # cargo-audit 0.23.0 only prints a failed yank check ("couldn't check if the package is
    # yanked", src/auditor.rs, check_for_yanked_crates) and keeps exit code 0, so the output
    # is searched for it. Native stderr lines must not stop the script here.
    $ErrorActionPreference = 'Continue'
    $auditOutput = & cargo @auditArgs 2>&1
    $auditExit = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    $auditOutput | ForEach-Object { Write-Host $_ }
    if ($auditExit -ne 0) { throw 'cargo audit reports vulnerabilities.' }
    if ($auditOutput | Where-Object { "$_" -match "couldn't check if the package is yanked" }) {
        throw 'cargo audit incomplete: the check for yanked versions failed, usually because of the network. Please run it again later.'
    }
    Write-CheckDuration 'cargo audit'

    Write-Host 'Checking licences, sources and maintenance status (cargo deny) ...'
    $stepTime.Restart()
    & cargo deny --manifest-path $manifest check
    if ($LASTEXITCODE -ne 0) { throw 'cargo deny check failed.' }
    Write-CheckDuration 'cargo deny'

    Write-Host 'Code checks completed successfully.'
} catch {
    [Console]::Error.WriteLine("Code check failed: $($_.Exception.Message)")
    exit 1
} finally {
    if ($stepTime.IsRunning) {
        Write-CheckDuration 'Aborted check'
    }
    Write-Host ('Code checks in total: {0:N2} s' -f $checksTime.Elapsed.TotalSeconds)
}
