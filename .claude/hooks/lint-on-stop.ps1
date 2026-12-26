# Stop hook (Claude Code + Antigravity): lint what changed this session.
# - Normalizes repoRoot via `git rev-parse --show-toplevel` (handles subdirectories and EnterWorktree).
# - Reads `git -c core.quotepath=false status --porcelain -uall -z` as UTF-8 so Vietnamese paths,
#   spaces, untracked directories, renames (both sides), and deletions are never missed.
# - Stores stamp + SHA-256 of structural (D/R/C) entries in the worktree's own git dir, timestamped
#   at `$runStart` (before lint runs) so edits during lint are caught and deletions never loop forever.
param(
    [ValidateSet('claude', 'agy')]
    [string]$Format = 'claude'
)

function Emit-Allow {
    if ($Format -eq 'agy') { [Console]::Out.WriteLine('{}') }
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

function Invoke-GitUtf8([string]$cwd, [string[]]$gitArgs) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = 'git'
    $psi.Arguments = ($gitArgs -join ' ')
    $psi.WorkingDirectory = $cwd
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.CreateNoWindow = $true
    $p = New-Object System.Diagnostics.Process
    $p.StartInfo = $psi
    [void]$p.Start()
    $out = $p.StandardOutput.ReadToEnd()
    [void]$p.StandardError.ReadToEnd()
    $p.WaitForExit()
    if ($p.ExitCode -ne 0) { return $null }
    return $out
}

function Get-Sha256Hex([string]$text) {
    if (-not $text) { return '' }
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($text)
        return ([System.BitConverter]::ToString($sha.ComputeHash($bytes)) -replace '-', '').ToLowerInvariant()
    } finally {
        $sha.Dispose()
    }
}

try {
    $raw = [Console]::In.ReadToEnd()
    if ([string]::IsNullOrWhiteSpace($raw)) { Emit-Allow }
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

# Resolve starting dir: prefer payload.cwd in Claude so EnterWorktree checks the active worktree.
$startDir = $null
if ($Format -eq 'agy') {
    if ($payload.cwd) { $startDir = [string]$payload.cwd }
    elseif ($payload.workspacePaths -and $payload.workspacePaths.Count -gt 0) { $startDir = [string]$payload.workspacePaths[0] }
} else {
    if ($payload.cwd) { $startDir = [string]$payload.cwd }
    elseif ($env:CLAUDE_PROJECT_DIR) { $startDir = [string]$env:CLAUDE_PROJECT_DIR }
}
if (-not $startDir) {
    $startDir = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
}
if (-not (Test-Path -LiteralPath $startDir)) { Emit-Allow }

# Normalize to worktree root so opening a session in a subdirectory (e.g. desktop/) still works.
$topLevel = Invoke-GitUtf8 $startDir @('rev-parse', '--show-toplevel')
$repoRoot = if ($topLevel) { $topLevel.Trim() } else { $startDir }
if (-not (Test-Path -LiteralPath $repoRoot)) { Emit-Allow }
Set-Location -LiteralPath $repoRoot

$gitDirRaw = Invoke-GitUtf8 $repoRoot @('rev-parse', '--git-dir')
if ($gitDirRaw) {
    $gitDir = $gitDirRaw.Trim()
    if (-not [System.IO.Path]::IsPathRooted($gitDir)) { $gitDir = Join-Path $repoRoot $gitDir }
    $stamp = Join-Path $gitDir 'sysvane-lint.stamp'
} else {
    $stamp = Join-Path $env:TEMP ("sysvane-lint-" + (Get-Sha256Hex $repoRoot.ToLowerInvariant()).Substring(0, 12) + '.stamp')
}

$since = [datetime]::MinValue
$prevStructHash = ''
if (Test-Path -LiteralPath $stamp) {
    $item = Get-Item -LiteralPath $stamp
    $since = $item.LastWriteTimeUtc
    $prevStructHash = (Get-Content -Raw -LiteralPath $stamp -ErrorAction SilentlyContinue)
    if ($null -eq $prevStructHash) { $prevStructHash = '' } else { $prevStructHash = $prevStructHash.Trim() }
}

# Capture start time BEFORE lint runs so files modified during clippy/tsc are not masked.
$runStart = (Get-Date).ToUniversalTime()

$porcelain = Invoke-GitUtf8 $repoRoot @('-c', 'core.quotepath=false', 'status', '--porcelain', '-uall', '-z')
if ($null -eq $porcelain) { Emit-Allow }

$tokens = $porcelain.Split([char]0)
$touched = New-Object System.Collections.Generic.List[string]
$structEntries = New-Object System.Collections.Generic.List[string]
$structPaths = New-Object System.Collections.Generic.List[string]

for ($i = 0; $i -lt $tokens.Length; $i++) {
    $entry = $tokens[$i]
    if ($entry.Length -lt 4) { continue }
    $x = $entry[0]
    $y = $entry[1]
    $path = $entry.Substring(3)
    if ($x -eq 'R' -or $x -eq 'C' -or $y -eq 'R' -or $y -eq 'C') {
        $oldPath = if (($i + 1) -lt $tokens.Length) { $tokens[++$i] } else { '' }
        $structEntries.Add("$x$y`t$path`t$oldPath")
        $structPaths.Add($path)
        if ($oldPath) { $structPaths.Add($oldPath) }
        # Fall through so subsequent edits on RM/CM files still check LastWriteTimeUtc > $since.
    } elseif ($x -eq 'D' -or $y -eq 'D') {
        $structEntries.Add("$x$y`t$path")
        $structPaths.Add($path)
        continue
    }
    $full = Join-Path $repoRoot ($path -replace '/', '\')
    if ((Test-Path -LiteralPath $full) -and -not (Get-Item -LiteralPath $full).PSIsContainer -and (Get-Item -LiteralPath $full).LastWriteTimeUtc -gt $since) {
        $touched.Add($path)
    }
}

$curStructSorted = ($structEntries | Sort-Object) -join "`n"
$curStructHash = Get-Sha256Hex $curStructSorted

$candidates = New-Object System.Collections.Generic.List[string]
foreach ($p in $touched) { $candidates.Add($p) }
if ($curStructHash -ne $prevStructHash) {
    foreach ($p in $structPaths) { $candidates.Add($p) }
}

$rust = $candidates | Where-Object { $_ -match '\.rs$|Cargo\.toml$' }
$ts = $candidates | Where-Object { $_ -match '^desktop/src/.*\.(ts|tsx)$' }
$errors = @()

if ($rust) {
    $out = cargo fmt --all -- --check 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { $errors += "cargo fmt --check:`n$out" }
    $out = cargo clippy -p sysvane-core -p sysvane-wire -p sysvane-ui-logic -p sysvane-gpui -p sysvane-cli --all-targets -- -D warnings 2>&1 | Out-String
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

[System.IO.File]::WriteAllText($stamp, $curStructHash, [System.Text.Encoding]::UTF8)
(Get-Item -LiteralPath $stamp).LastWriteTimeUtc = $runStart
Emit-Allow
