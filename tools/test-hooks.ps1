# Pure JSON stdin test suite for SysVane safety and stop hooks.
# Never executes any blocked command; only feeds JSON payloads into the hook scripts.
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\test-hooks.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\test-hooks.ps1 -GuardScript <old.ps1> -LintScript <old-lint.ps1>
param(
    [string]$GuardScript = '',
    [string]$LintScript = '',
    [string]$ClaudeSettings = '',
    [string]$AgyHooksJson = '',
    [switch]$SkipLint
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $GuardScript) { $GuardScript = Join-Path $repoRoot '.claude\hooks\guard-monitor.ps1' }
if (-not $LintScript) { $LintScript = Join-Path $repoRoot '.claude\hooks\lint-on-stop.ps1' }
if (-not $ClaudeSettings) { $ClaudeSettings = Join-Path $repoRoot '.claude\settings.json' }
if (-not $AgyHooksJson) { $AgyHooksJson = Join-Path $repoRoot '.agents\plugins\sysvane\hooks.json' }

$passed = 0
$failed = 0
$failures = @()

function Record-Result([string]$name, [bool]$ok, [string]$detail = '') {
    if ($ok) {
        $script:passed++
        Write-Host "PASS  $name"
    } else {
        $script:failed++
        $msg = "FAIL  $name"
        if ($detail) { $msg += " -- $detail" }
        $script:failures += $msg
        Write-Host $msg -ForegroundColor Red
    }
}

function Invoke-Hook([string]$scriptPath, [string]$stdinText, [string[]]$extraArgs = @(), [hashtable]$envOverride = @{}) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = 'powershell.exe'
    $quotedScript = '"' + $scriptPath.Replace('"', '\"') + '"'
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $quotedScript) + $extraArgs
    $psi.Arguments = ($argList -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    # Never inherit SYSVANE_ALLOW_UNSAFE into hook tests.
    $psi.EnvironmentVariables.Remove('SYSVANE_ALLOW_UNSAFE')
    foreach ($k in $envOverride.Keys) {
        $psi.EnvironmentVariables[$k] = [string]$envOverride[$k]
    }
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()
    $proc.StandardInput.Write($stdinText)
    $proc.StandardInput.Close()
    $stdout = $proc.StandardOutput.ReadToEnd()
    $stderr = $proc.StandardError.ReadToEnd()
    $proc.WaitForExit()
    return [pscustomobject]@{
        ExitCode = $proc.ExitCode
        StdOut   = $stdout.Trim()
        StdErr   = $stderr.Trim()
    }
}

function Test-ClaudeGuard([string]$name, [string]$json, [bool]$expectBlock) {
    $r = Invoke-Hook -scriptPath $GuardScript -stdinText $json
    if ($expectBlock) {
        Record-Result $name ($r.ExitCode -eq 2) "expected exit 2, got $($r.ExitCode) stdout='$($r.StdOut)' stderr='$($r.StdErr)'"
    } else {
        Record-Result $name ($r.ExitCode -eq 0) "expected exit 0, got $($r.ExitCode) stderr='$($r.StdErr)'"
    }
}

function Test-AgyGuard([string]$name, [string]$json, [string]$expectDecision) {
    $r = Invoke-Hook -scriptPath $GuardScript -stdinText $json -extraArgs @('-Format', 'agy')
    $decision = ''
    try {
        $obj = $r.StdOut | ConvertFrom-Json
        $decision = [string]$obj.decision
    } catch {
        $decision = "<invalid json: $($r.StdOut)>"
    }
    $ok = ($r.ExitCode -eq 0) -and ($decision -eq $expectDecision)
    Record-Result $name $ok "expected exit 0 + decision='$expectDecision', got exit $($r.ExitCode) decision='$decision' stderr='$($r.StdErr)'"
}

Write-Host "=== Config matchers ==="
if (Test-Path -LiteralPath $ClaudeSettings) {
    $cs = Get-Content -Raw -LiteralPath $ClaudeSettings | ConvertFrom-Json
    $cm = [string]$cs.hooks.PreToolUse[0].matcher
    foreach ($t in @('Bash', 'PowerShell', 'mcp__fastsh__run', 'mcp__fastsh__run_batch', 'mcp__fastsh__session')) {
        Record-Result "claude matcher hits $t" ($t -match $cm) "matcher='$cm'"
    }
}
if (Test-Path -LiteralPath $AgyHooksJson) {
    $ah = Get-Content -Raw -LiteralPath $AgyHooksJson | ConvertFrom-Json
    $am = [string]$ah.'sysvane-safety'.PreToolUse[0].matcher
    foreach ($t in @('run_command', 'call_mcp_tool', 'mcp__fastsh__run')) {
        Record-Result "agy matcher hits $t" ($t -match $am) "matcher='$am'"
    }
    $agyDir = Split-Path -Parent $AgyHooksJson
    foreach ($ev in @('PreToolUse', 'PostToolUse', 'Stop')) {
        $cmdStr = if ($ev -eq 'Stop') { [string]$ah.'sysvane-safety'.$ev[0].command } else { [string]$ah.'sysvane-safety'.$ev[0].hooks[0].command }
        if ($cmdStr -match '-File\s+(\S+)') {
            $rel = $Matches[1].Trim('"')
            $resolved = Join-Path $agyDir $rel
            Record-Result "agy $ev script exists ($rel)" (Test-Path -LiteralPath $resolved) "missing: $resolved"
        } else {
            Record-Result "agy $ev script path parseable" $false "cmd='$cmdStr'"
        }
    }
}

Write-Host "`n=== Claude guard-monitor: Bash/PowerShell ==="
$claudeCases = @(
    @{ n = 'bash block ddc 0x60';          b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0x60 15' } } }
    @{ n = 'bash block ddc 0x04';          b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set-value 0x04 1' } } }
    @{ n = 'bash block ddc 0xD6';          b = $true;  j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'sysvane-ddc set 0xD6 4' } } }
    @{ n = 'bash block ddc 0xC6';          b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0xC6 1' } } }
    @{ n = 'bash block confirm-input';     b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0x10 50 --confirm-input' } } }
    @{ n = 'bash block monitorcontrol';    b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'python -c "monitorcontrol.set_power_mode(4)"' } } }
    @{ n = 'bash block set_vcp 0x60';      b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'set_vcp 0x60 15' } } }
    @{ n = 'bash block apply-dual input';  b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'apply-dual --include-input' } } }
    @{ n = 'bash block SetVCPFeature 60';  b = $true;  j = @{ tool_name = 'PowerShell'; tool_input = @{ command = '[Ddc]::SetVCPFeature($h, 0x60, 15)' } } }
    @{ n = 'bash block SetVCPFeature D6';  b = $true;  j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'SetVCPFeature(h, (byte)0xD6, 4)' } } }
    @{ n = 'bash block SetVCPFeature 96';  b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'python -c "dxva2.SetVCPFeature(h, 96, 15)"' } } }
    @{ n = 'bash block SetVCPFeature c_ubyte'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'python -c "SetVCPFeature(h, c_ubyte(0xC6), 1)"' } } }
    @{ n = 'bash block agent-desktop no app'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot' } } }
    @{ n = 'bash block agent-desktop other app'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot --app notepad.exe' } } }
    @{ n = 'bash block agent-desktop headed'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot --app sysvane-ui.exe --headed' } } }
    @{ n = 'bash block agent-desktop close-app'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop close-app --app sysvane-ui.exe' } } }
    @{ n = 'bash block agent-desktop launch calc'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop launch calc.exe' } } }
    @{ n = 'bash allow git status';        b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'git status' } } }
    @{ n = 'bash allow rg SetVCPFeature';  b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg -n SetVCPFeature core/' } } }
    @{ n = 'bash allow SetVCPFeature 0x10'; b = $false; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'SetVCPFeature($h, 0x10, 50)' } } }
    @{ n = 'bash allow ddc brightness';    b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0x10 50' } } }
    @{ n = 'bash allow agent-desktop ui';  b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot --app sysvane-ui.exe' } } }
    @{ n = 'bash allow agent-desktop help'; b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop --help' } } }
)
foreach ($tc in $claudeCases) {
    Test-ClaudeGuard $tc.n ($tc.j | ConvertTo-Json -Depth 6 -Compress) $tc.b
}

Write-Host "`n=== Claude guard-monitor: mcp__fastsh__* ==="
$fastshCases = @(
    @{ n = 'fastsh run block ddc 0x60';      b = $true;  j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'sysvane-ddc set 0x60 15' } } }
    @{ n = 'fastsh run block SetVCPFeature'; b = $true;  j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'SetVCPFeature(h, 0x04, 1)' } } }
    @{ n = 'fastsh run block agent-desktop'; b = $true;  j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'agent-desktop snapshot' } } }
    @{ n = 'fastsh run allow cargo test';    b = $false; j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'cargo test -p sysvane-core' } } }
    @{ n = 'fastsh batch cmds block 2nd';    b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('git status', 'sysvane-ddc set 0xD6 4') } } }
    @{ n = 'fastsh batch cmds single allow'; b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('git status') } } }
    @{ n = 'fastsh batch cmds single block'; b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('sysvane-ddc set 0x60 15') } } }
    @{ n = 'fastsh batch cmds allow';        b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('git status', 'rg foo src/') } } }
    @{ n = 'fastsh batch jobs single allow'; b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ jobs = @(@{ id = 'a'; cmd = 'git status' }) } } }
    @{ n = 'fastsh batch jobs block';        b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ jobs = @(@{ id = 'a'; cmd = 'git status' }, @{ id = 'b'; after = @('a'); cmd = 'agent-desktop snapshot --app notepad' }) } } }
    @{ n = 'fastsh batch jobs allow';        b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ jobs = @(@{ id = 'a'; cmd = 'git status' }, @{ id = 'b'; after = @('a'); cmd = 'cargo fmt --all -- --check' }) } } }
    @{ n = 'fastsh batch both block in job'; b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cmds = @('git status'); jobs = @(@{ cmd = 'set_vcp 0x60 15' }) } } }
    @{ n = 'fastsh session start block';     b = $true;  j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'start'; cmd = 'agent-desktop press --headed' } } }
    @{ n = 'fastsh session start allow';     b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'start'; cmd = 'powershell -NoProfile' } } }
    @{ n = 'fastsh session write block';     b = $true;  j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'write'; id = 's1'; input = "echo hi`r`nsysvane-ddc set 0x60 15`r`n" } } }
    @{ n = 'fastsh session write block cr';  b = $true;  j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'write'; id = 's1'; input = "echo hi`ragent-desktop snapshot" } } }
    @{ n = 'fastsh session write allow';     b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'write'; id = 's1'; input = "git status`n" } } }
    @{ n = 'fastsh session read allow';      b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'read'; id = 's1' } } }
    @{ n = 'fastsh session kill allow';      b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'kill'; id = 's1' } } }
    @{ n = 'fastsh session list allow';      b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'list' } } }
)
foreach ($tc in $fastshCases) {
    Test-ClaudeGuard $tc.n ($tc.j | ConvertTo-Json -Depth 6 -Compress) $tc.b
}

Write-Host "`n=== Claude guard-monitor: fail-closed on unreadable payloads ==="
$badCases = @(
    @{ n = 'fail-closed empty stdin';            raw = '' }
    @{ n = 'fail-closed invalid json';           raw = '{broken' }
    @{ n = 'fail-closed json array';             raw = '[]' }
    @{ n = 'fail-closed missing tool_input';     raw = '{"tool_name":"Bash"}' }
    @{ n = 'fail-closed bash non-string cmd';    raw = '{"tool_name":"Bash","tool_input":{"command":123}}' }
    @{ n = 'fail-closed fastsh run missing cmd'; raw = '{"tool_name":"mcp__fastsh__run","tool_input":{"cwd":"C:\\x"}}' }
    @{ n = 'fail-closed fastsh run bad type';    raw = '{"tool_name":"mcp__fastsh__run","tool_input":{"cmd":["ls"]}}' }
    @{ n = 'fail-closed batch empty';            raw = '{"tool_name":"mcp__fastsh__run_batch","tool_input":{"cwd":"C:\\x"}}' }
    @{ n = 'fail-closed batch bad cmds item';    raw = '{"tool_name":"mcp__fastsh__run_batch","tool_input":{"cmds":["ls",42]}}' }
    @{ n = 'fail-closed batch job missing cmd';  raw = '{"tool_name":"mcp__fastsh__run_batch","tool_input":{"jobs":[{"id":"a"}]}}' }
    @{ n = 'fail-closed session bad action';     raw = '{"tool_name":"mcp__fastsh__session","tool_input":{"action":"eval","cmd":"ls"}}' }
    @{ n = 'fail-closed session write no input'; raw = '{"tool_name":"mcp__fastsh__session","tool_input":{"action":"write","id":"s1"}}' }
    @{ n = 'fail-closed unknown fastsh tool';    raw = '{"tool_name":"mcp__fastsh__future","tool_input":{"x":"ls"}}' }
)
foreach ($tc in $badCases) {
    Test-ClaudeGuard $tc.n $tc.raw $true
}

Write-Host "`n=== Antigravity format (-Format agy) ==="
$agyCases = @(
    @{ n = 'agy run_command block ddc';       d = 'deny';  j = @{ toolCall = @{ name = 'run_command'; args = @{ CommandLine = 'sysvane-ddc set 0x60 15' } } } }
    @{ n = 'agy run_command allow git';       d = 'allow'; j = @{ toolCall = @{ name = 'run_command'; args = @{ CommandLine = 'git status' } } } }
    @{ n = 'agy call_mcp_tool fastsh run block'; d = 'deny'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = @{ cmd = 'sysvane-ddc set 0xD6 4' } } } } }
    @{ n = 'agy call_mcp_tool fastsh run str block'; d = 'deny'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = '{"cmd":"agent-desktop snapshot"}' } } } }
    @{ n = 'agy call_mcp_tool fastsh batch block'; d = 'deny'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run_batch'; Arguments = @{ jobs = @(@{ cmd = 'SetVCPFeature(h, 0x60, 15)' }) } } } } }
    @{ n = 'agy call_mcp_tool fastsh session write block'; d = 'deny'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'session'; Arguments = @{ action = 'write'; id = 's1'; input = 'sysvane-ddc set 0x04 1' } } } } }
    @{ n = 'agy call_mcp_tool fastsh run allow'; d = 'allow'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = @{ cmd = 'git status' } } } } }
    @{ n = 'agy call_mcp_tool pane allow';    d = 'allow'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'pane'; ToolName = 'panes_list'; Arguments = @{} } } } }
    @{ n = 'agy call_mcp_tool fastsh bad args deny'; d = 'deny'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = '{bad' } } } }
    @{ n = 'agy call_mcp_tool no server deny'; d = 'deny'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ToolName = 'run'; Arguments = @{ cmd = 'ls' } } } } }
)
foreach ($tc in $agyCases) {
    Test-AgyGuard $tc.n ($tc.j | ConvertTo-Json -Depth 8 -Compress) $tc.d
}
Test-AgyGuard 'agy invalid json deny' '{broken' 'deny'
Test-AgyGuard 'agy empty stdin deny' '' 'deny'

if (-not $SkipLint) {
    Write-Host "`n=== lint-on-stop.ps1: untracked dirs & per-worktree stamp ==="
    $tmpBase = Join-Path ([System.IO.Path]::GetTempPath()) ("sysvane-hook-test-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    try {
        $wtA = Join-Path $tmpBase 'wt-a'
        $wtB = Join-Path $tmpBase 'wt-b'
        $fakeTemp = Join-Path $tmpBase 'tmp'
        New-Item -ItemType Directory -Force -Path $wtA, $fakeTemp | Out-Null
        Push-Location $wtA
        git init -q
        git config user.email 'test@example.com'
        git config user.name 'Test'
        Set-Content -Path (Join-Path $wtA 'Cargo.toml') -Value "[package]`nname = `"dummy`"`nversion = `"0.1.0`"`nedition = `"2024`"`n"
        New-Item -ItemType Directory -Force -Path (Join-Path $wtA 'src') | Out-Null
        Set-Content -Path (Join-Path $wtA 'src\lib.rs') -Value "pub fn ok() {}`n"
        git add -A
        git commit -q -m "init"
        git worktree add -q -b wt-b $wtB
        Pop-Location

        # 1. Clean pass in wt-a creates a stamp inside wt-a's git dir, NOT shared %TEMP%\sysvane-lint.stamp.
        $tempStamp = Join-Path $fakeTemp 'sysvane-lint.stamp'
        $rClean = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{
            CLAUDE_PROJECT_DIR = $wtA
            TEMP               = $fakeTemp
        }
        $gitDirA = (git -C $wtA rev-parse --git-dir).Trim()
        if (-not [System.IO.Path]::IsPathRooted($gitDirA)) { $gitDirA = Join-Path $wtA $gitDirA }
        $stampA = Join-Path $gitDirA 'sysvane-lint.stamp'
        Record-Result 'lint clean pass exits 0' ($rClean.ExitCode -eq 0) "exit=$($rClean.ExitCode) stderr=$($rClean.StdErr)"
        Record-Result 'lint creates per-worktree stamp in wt-a git dir' (Test-Path -LiteralPath $stampA) "missing $stampA"
        Record-Result 'lint does not create shared %TEMP% stamp' (-not (Test-Path -LiteralPath $tempStamp)) "created $tempStamp"

        # 2. Untracked file inside a brand-new untracked directory in wt-b MUST be detected,
        #    even when its mtime is older than wt-a's stamp (and even if shared %TEMP% stamp is newer)!
        $nestedDir = Join-Path $wtB 'src\newdir'
        New-Item -ItemType Directory -Force -Path $nestedDir | Out-Null
        $nestedRs = Join-Path $nestedDir 'bad.rs'
        Set-Content -Path $nestedRs -Value "pub fn   bad( ){   let x=1;}`n"
        $past = (Get-Date).AddSeconds(-10)
        (Get-Item -LiteralPath $nestedRs).LastWriteTime = $past
        Start-Sleep -Milliseconds 100
        if (Test-Path -LiteralPath $stampA) { (Get-Item -LiteralPath $stampA).LastWriteTime = Get-Date }
        Set-Content -Path $tempStamp -Value ''

        $shimDir = Join-Path $tmpBase 'shim'
        New-Item -ItemType Directory -Force -Path $shimDir | Out-Null
        Set-Content -Path (Join-Path $shimDir 'cargo.cmd') -Value "@echo off`r`necho FAKE_CARGO %*`r`nexit /b 1`r`n"
        $rB = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{
            CLAUDE_PROJECT_DIR = $wtB
            TEMP               = $fakeTemp
            PATH               = "$shimDir;$($env:PATH)"
        }
        $detected = ($rB.ExitCode -eq 2) -and ($rB.StdErr -match 'FAKE_CARGO fmt')
        Record-Result 'lint detects untracked file in new dir despite newer wt-a/TEMP stamp' $detected "exit=$($rB.ExitCode) stderr=$($rB.StdErr)"

        # 3. Antigravity Stop format emits JSON decision='continue' with exit 0 on lint failure.
        $agyStopPayload = (@{ workspacePaths = @($wtB); terminationReason = 'NO_TOOL_CALL'; continuationActive = $false } | ConvertTo-Json -Compress)
        $rAgy = Invoke-Hook -scriptPath $LintScript -stdinText $agyStopPayload -extraArgs @('-Format', 'agy') -envOverride @{
            TEMP = $fakeTemp
            PATH = "$shimDir;$($env:PATH)"
        }
        $agyDecision = ''
        try { $agyDecision = [string](($rAgy.StdOut | ConvertFrom-Json).decision) } catch { $agyDecision = "<invalid: $($rAgy.StdOut)>" }
        Record-Result 'lint agy format returns decision=continue on failure' (($rAgy.ExitCode -eq 0) -and ($agyDecision -eq 'continue')) "exit=$($rAgy.ExitCode) decision='$agyDecision' stdout='$($rAgy.StdOut)'"
    } finally {
        if (Test-Path -LiteralPath $tmpBase) {
            Remove-Item -Recurse -Force -LiteralPath $tmpBase -ErrorAction SilentlyContinue
        }
    }
}

Write-Host "`nSummary: $passed passed, $failed failed"
if ($failed -gt 0) { exit 1 }
exit 0
