# Stop hook for Antigravity: lint what changed this session.
# Rust changed -> cargo fmt --check + clippy -D warnings. desktop/src changed -> tsc --noEmit.
try {
    $raw = [Console]::In.ReadToEnd()
    if ([string]::IsNullOrWhiteSpace($raw)) {
        [Console]::Out.WriteLine('{}')
        exit 0
    }
    $payload = $raw | ConvertFrom-Json
} catch {
    [Console]::Out.WriteLine('{}')
    exit 0
}

# A second pass after a block must not loop.
if ($payload.continuationActive -eq $true) {
    [Console]::Out.WriteLine('{}')
    exit 0
}
if ($payload.terminationReason -and $payload.terminationReason -ne 'NO_TOOL_CALL') {
    [Console]::Out.WriteLine('{}')
    exit 0
}

$repoRoot = $null
if ($payload.workspacePaths -and $payload.workspacePaths.Count -gt 0) {
    $repoRoot = [string]$payload.workspacePaths[0]
} elseif ($payload.cwd) {
    $repoRoot = [string]$payload.cwd
} else {
    $repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..\..')).Path
}

if (-not (Test-Path -LiteralPath $repoRoot)) {
    [Console]::Out.WriteLine('{}')
    exit 0
}

Set-Location -LiteralPath $repoRoot
$changed = git status --porcelain 2>$null | ForEach-Object {
    if ($_.Length -ge 4) {
        $p = $_.Substring(3).Trim('"')
        if ($p -match ' -> (.+)$') { $p = $Matches[1].Trim('"') }
        $p
    }
}

# Lint only files touched since the last clean pass, not the whole dirty tree.
$stamp = Join-Path $env:TEMP 'sysvane-agy-lint.stamp'
$since = if (Test-Path -LiteralPath $stamp) { (Get-Item -LiteralPath $stamp).LastWriteTime } else { [datetime]::MinValue }
$changed = $changed | Where-Object {
    $_ -and (Test-Path -LiteralPath $_) -and -not (Get-Item -LiteralPath $_).PSIsContainer -and (Get-Item -LiteralPath $_).LastWriteTime -gt $since
}

$rust = $changed | Where-Object { $_ -match '\.rs$|Cargo\.toml$' }
$ts = $changed | Where-Object { $_ -match '^desktop/src/.*\.(ts|tsx)$' }
$errors = @()

if ($rust) {
    $out = cargo fmt --all -- --check 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { $errors += "cargo fmt --check:`n$out" }
    $out = cargo clippy -p sysvane-core -p sysvane-wire --all-targets -- -D warnings 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { $errors += "cargo clippy:`n$out" }
}

if ($ts) {
    Push-Location (Join-Path $repoRoot 'desktop')
    $out = npx tsc --noEmit 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { $errors += "tsc --noEmit:`n$out" }
    Pop-Location
}

if ($errors) {
    $msg = ($errors -join "`n").Trim()
    [Console]::Out.WriteLine((@{ decision = 'continue'; reason = $msg } | ConvertTo-Json -Compress))
    exit 0
}

New-Item -ItemType File -Force -Path $stamp | Out-Null
[Console]::Out.WriteLine('{}')
exit 0
