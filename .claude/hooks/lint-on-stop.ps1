# Stop hook (Claude Code + Antigravity): lint what changed this session.
# Rust changed -> cargo fmt --check + clippy -D warnings. desktop/src changed -> tsc --noEmit.
# Uses git status -uall so files inside new untracked directories are never missed, and stores the
# lint stamp inside each worktree's own git dir so parallel worktrees never mask one another.
param(
    [ValidateSet('claude', 'agy')]
    [string]$Format = 'claude'
)

function Emit-Allow {
    if ($Format -eq 'agy') {
        [Console]::Out.WriteLine('{}')
    }
    exit 0
}

function Emit-Block([string]$msg) {
    if ($Format -eq 'agy') {
        [Console]::Out.WriteLine((@{ decision = 'continue'; reason = $msg } | ConvertTo-Json -Compress))
        exit 0
    }
    [Console]::Error.WriteLine($msg)
    exit 2
}

try {
    $raw = [Console]::In.ReadToEnd()
    if ([string]::IsNullOrWhiteSpace($raw)) {
        Emit-Allow
    }
    $payload = $raw | ConvertFrom-Json
} catch {
    Emit-Allow
}

# A second pass after a block must not loop.
if ($Format -eq 'agy') {
    if ($payload.continuationActive -eq $true) { Emit-Allow }
    if ($payload.terminationReason -and $payload.terminationReason -ne 'NO_TOOL_CALL') { Emit-Allow }
} else {
    if ($payload.stop_hook_active) { Emit-Allow }
}

$repoRoot = $null
if ($Format -eq 'agy') {
    if ($payload.workspacePaths -and $payload.workspacePaths.Count -gt 0) {
        $repoRoot = [string]$payload.workspacePaths[0]
    } elseif ($payload.cwd) {
        $repoRoot = [string]$payload.cwd
    }
} else {
    if ($env:CLAUDE_PROJECT_DIR) {
        $repoRoot = [string]$env:CLAUDE_PROJECT_DIR
    } elseif ($payload.cwd) {
        $repoRoot = [string]$payload.cwd
    }
}
if (-not $repoRoot) {
    $repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
}
if (-not (Test-Path -LiteralPath $repoRoot)) {
    Emit-Allow
}

Set-Location -LiteralPath $repoRoot

$gitDir = (git rev-parse --git-dir 2>$null | Out-String).Trim()
if ($gitDir) {
    if (-not [System.IO.Path]::IsPathRooted($gitDir)) {
        $gitDir = Join-Path $repoRoot $gitDir
    }
    $stamp = Join-Path $gitDir 'sysvane-lint.stamp'
} else {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($repoRoot.ToLowerInvariant())
        $hash = ([System.BitConverter]::ToString($sha.ComputeHash($bytes)) -replace '-', '').Substring(0, 12)
    } finally {
        $sha.Dispose()
    }
    $stamp = Join-Path $env:TEMP "sysvane-lint-$hash.stamp"
}

$changed = git status --porcelain -uall 2>$null | ForEach-Object {
    if ($_.Length -ge 4) {
        $p = $_.Substring(3).Trim('"')
        if ($p -match ' -> (.+)$') { $p = $Matches[1].Trim('"') }
        $p
    }
}

# Lint only files touched since the last clean pass in this worktree, not the whole dirty tree.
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
    $desktopDir = Join-Path $repoRoot 'desktop'
    if (Test-Path -LiteralPath $desktopDir) {
        Push-Location -LiteralPath $desktopDir
        try {
            $out = npx tsc --noEmit 2>&1 | Out-String
            if ($LASTEXITCODE -ne 0) { $errors += "tsc --noEmit:`n$out" }
        } finally {
            Pop-Location
        }
    }
}

if ($errors) {
    Emit-Block ($errors -join "`n").Trim()
}

New-Item -ItemType File -Force -Path $stamp | Out-Null
Emit-Allow
