# Pure JSON stdin test suite for SysVane safety and stop hooks.
# Runs independent guard cases in parallel via a PowerShell runspace pool for speed (~15-20s).
# Never executes any blocked command; only feeds JSON payloads into the hook scripts.
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\test-hooks.ps1
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\test-hooks.ps1 -GuardScript <old.ps1> -LintScript <old-lint.ps1> -ClaudeSettings <old.json> -AgyHooksJson <old.json>
param(
    [string]$GuardScript = '',
    [string]$LintScript = '',
    [string]$ClaudeSettings = '',
    [string]$AgyHooksJson = '',
    [int]$Throttle = 8,
    [switch]$SkipLint
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $GuardScript) { $GuardScript = Join-Path $repoRoot '.claude\hooks\guard-monitor.ps1' }
if (-not $LintScript) { $LintScript = Join-Path $repoRoot '.claude\hooks\lint-on-stop.ps1' }
if (-not $ClaudeSettings) { $ClaudeSettings = Join-Path $repoRoot '.claude\settings.json' }
if (-not $AgyHooksJson) { $AgyHooksJson = Join-Path $repoRoot '.agents\plugins\sysvane\hooks.json' }

$swTotal = [System.Diagnostics.Stopwatch]::StartNew()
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

function Invoke-Hook([string]$scriptPath, [string]$stdinText, [string[]]$extraArgs = @(), [hashtable]$envOverride = @{}, [string]$commandOverride = '') {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = 'powershell.exe'
    if ($commandOverride) {
        $psi.Arguments = $commandOverride
    } else {
        $quotedScript = '"' + $scriptPath.Replace('"', '\"') + '"'
        $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $quotedScript) + $extraArgs
        $psi.Arguments = ($argList -join ' ')
    }
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    # Never inherit SYSVANE_ALLOW_UNSAFE into hook tests.
    $psi.EnvironmentVariables.Remove('SYSVANE_ALLOW_UNSAFE')
    foreach ($k in $envOverride.Keys) {
        if ($null -eq $envOverride[$k]) {
            $psi.EnvironmentVariables.Remove($k)
        } else {
            $psi.EnvironmentVariables[$k] = [string]$envOverride[$k]
        }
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

# Build config matcher checks
Write-Host "=== Config matchers & launcher ==="
$cs = $null
if (Test-Path -LiteralPath $ClaudeSettings) {
    $cs = Get-Content -Raw -LiteralPath $ClaudeSettings | ConvertFrom-Json
    $preHandler = $cs.hooks.PreToolUse[0].hooks[0]
    $cm = [string]$cs.hooks.PreToolUse[0].matcher
    foreach ($t in @('Bash', 'PowerShell', 'mcp__fastsh__run', 'mcp__fastsh__run_batch', 'mcp__fastsh__session')) {
        Record-Result "claude matcher hits $t" ($t -match $cm) "matcher='$cm'"
    }
    foreach ($t in @('BashOutput', 'KillBash', 'mcp__x__PowerShellDoc', 'myBash')) {
        Record-Result "claude matcher skips $t" ($t -notmatch $cm) "matcher='$cm' matched '$t'"
    }
    Record-Result "claude PreToolUse has onFailure=block" ($preHandler.onFailure -eq 'block') "onFailure='$($preHandler.onFailure)'"

    # Test real PreToolUse launcher from repo root, desktop/ subdir, and missing directory
    $launcherArgs = @()
    foreach ($a in $preHandler.args) {
        if ($a -match '\s|\$|;|''|"') {
            $launcherArgs += ('"' + $a.Replace('"', '\"') + '"')
        } else {
            $launcherArgs += $a
        }
    }
    $launcherCmd = ($launcherArgs -join ' ')
    $unsafeJson = '{"tool_name":"Bash","tool_input":{"command":"sysvane-ddc set 0x60 15"}}'
    $safeJson = '{"tool_name":"Bash","tool_input":{"command":"git status"}}'
    $rSubBlock = Invoke-Hook -scriptPath '' -stdinText $unsafeJson -commandOverride $launcherCmd -envOverride @{ CLAUDE_PROJECT_DIR = (Join-Path $repoRoot 'desktop') }
    $rSubAllow = Invoke-Hook -scriptPath '' -stdinText $safeJson -commandOverride $launcherCmd -envOverride @{ CLAUDE_PROJECT_DIR = (Join-Path $repoRoot 'desktop') }
    $noHookDir = Join-Path ([System.IO.Path]::GetTempPath()) ('sv-nohook-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    $brokenDir = Join-Path ([System.IO.Path]::GetTempPath()) ('sv-broken-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force -Path $noHookDir, (Join-Path $brokenDir '.claude\hooks') | Out-Null
    Set-Content -Path (Join-Path $brokenDir '.claude\hooks\guard-monitor.ps1') -Value "function Broken( {`n"
    try {
        $rMissing = Invoke-Hook -scriptPath '' -stdinText $safeJson -commandOverride $launcherCmd -envOverride @{ CLAUDE_PROJECT_DIR = $noHookDir }
        $rBroken = Invoke-Hook -scriptPath '' -stdinText $unsafeJson -commandOverride $launcherCmd -envOverride @{ CLAUDE_PROJECT_DIR = $brokenDir }
    } finally {
        Remove-Item -Recurse -Force -LiteralPath $noHookDir, $brokenDir -ErrorAction SilentlyContinue
    }
    Record-Result 'claude launcher from desktop/ blocks unsafe' ($rSubBlock.ExitCode -eq 2) "exit=$($rSubBlock.ExitCode) stderr=$($rSubBlock.StdErr)"
    Record-Result 'claude launcher from desktop/ allows safe' ($rSubAllow.ExitCode -eq 0) "exit=$($rSubAllow.ExitCode) stderr=$($rSubAllow.StdErr)"
    Record-Result 'claude launcher missing script blocks' ($rMissing.ExitCode -eq 2) "exit=$($rMissing.ExitCode) stderr=$($rMissing.StdErr)"
    Record-Result 'claude launcher syntax-broken script blocks' ($rBroken.ExitCode -eq 2) "exit=$($rBroken.ExitCode) stderr=$($rBroken.StdErr)"
}
if (Test-Path -LiteralPath $AgyHooksJson) {
    $ah = Get-Content -Raw -LiteralPath $AgyHooksJson | ConvertFrom-Json
    $am = [string]$ah.'sysvane-safety'.PreToolUse[0].matcher
    foreach ($t in @('run_command', 'call_mcp_tool', 'mcp__fastsh__run')) {
        Record-Result "agy matcher hits $t" ($t -match $am) "matcher='$am'"
    }
    foreach ($t in @('run_command_extra', 'call_mcp_tool_v2', 'foo_mcp__fastsh__run')) {
        Record-Result "agy matcher skips $t" ($t -notmatch $am) "matcher='$am' matched '$t'"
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

# Collect all guard test cases for parallel execution
$guardJobs = New-Object System.Collections.Generic.List[hashtable]
function Add-Claude([string]$name, [string]$json, [bool]$expectBlock) {
    $guardJobs.Add(@{ Mode = 'claude'; Name = $name; Json = $json; ExpectBlock = $expectBlock })
}
function Add-Agy([string]$name, [string]$json, [string]$expectDecision) {
    $guardJobs.Add(@{ Mode = 'agy'; Name = $name; Json = $json; ExpectDecision = $expectDecision })
}

$claudeCases = @(
    @{ n = 'bash block ddc 0x60';               b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0x60 15' } } }
    @{ n = 'bash block ddc 0x04';               b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set-value 0x04 1' } } }
    @{ n = 'bash block ddc 0xD6';               b = $true;  j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'sysvane-ddc set 0xD6 4' } } }
    @{ n = 'bash block ddc 0xC6';               b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0xC6 1' } } }
    @{ n = 'bash block confirm-input';          b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0x10 50 --confirm-input' } } }
    @{ n = 'bash block monitorcontrol';         b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'python -c "monitorcontrol.set_power_mode(4)"' } } }
    @{ n = 'bash block set_vcp 0x60';           b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'set_vcp 0x60 15' } } }
    @{ n = 'bash block apply-dual input';       b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'apply-dual --include-input' } } }
    @{ n = 'bash block SetVCPFeature 60';       b = $true;  j = @{ tool_name = 'PowerShell'; tool_input = @{ command = '[Ddc]::SetVCPFeature($h, 0x60, 15)' } } }
    @{ n = 'bash block SetVCPFeature D6';       b = $true;  j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'SetVCPFeature(h, (byte)0xD6, 4)' } } }
    @{ n = 'bash block SetVCPFeature 96';       b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'python -c "dxva2.SetVCPFeature(h, 96, 15)"' } } }
    @{ n = 'bash block SetVCPFeature c_ubyte';  b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'python -c "SetVCPFeature(h, c_ubyte(0xC6), 1)"' } } }
    @{ n = 'bash block SetVCPFeature 0x60u8';   b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'SetVCPFeature(h, 0x60u8, 15)' } } }
    @{ n = 'bash block SetVCPFeature rg --pre'; b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg --pre=pwsh "SetVCPFeature(h, 0x60, 15)" src/' } } }
    @{ n = 'bash block SetVCPFeature git -c';   b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'git -c core.pager=pwsh diff "SetVCPFeature(h, 0x60, 15)"' } } }
    @{ n = 'bash block SetVCPFeature ext-diff'; b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'git diff --ext-diff "SetVCPFeature(h, 0x60, 15)"' } } }
    @{ n = 'bash block SetVCPFeature chained';  b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg foo src/; SetVCPFeature(h, 0x60, 15)' } } }
    @{ n = 'bash block SetVCPFeature rg subexpr'; b = $true; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'rg ([Ddc]::SetVCPFeature($h, 0x60, 15))' } } }
    @{ n = 'bash block SetVCPFeature rg array subexpr'; b = $true; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'rg @([Ddc]::SetVCPFeature($h, 0x60, 15))' } } }
    @{ n = 'bash block SetVCPFeature git commit subexpr'; b = $true; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'git commit -m ([Ddc]::SetVCPFeature($h, 0x60, 15))' } } }
    @{ n = 'bash block SetVCPFeature git show subexpr'; b = $true; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'git show (SetVCPFeature($h, 0x60, 15))' } } }
    @{ n = 'bash block SetVCPFeature rg.ps1';   b = $true;  j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'rg.ps1 SetVCPFeature(h, 0x60, 15)' } } }
    @{ n = 'bash block SetVCPFeature rg-ddc.ps1'; b = $true; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'rg-ddc.ps1 SetVCPFeature(h, 0x60, 15)' } } }
    @{ n = 'bash block SetVCPFeature rg/run.py'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg/run.py SetVCPFeature(h, 0x60, 15)' } } }
    @{ n = 'bash block SetVCPFeature dquote dollar-paren'; b = $true; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'rg "$(SetVCPFeature($h, 0x60, 15))"' } } }
    @{ n = 'bash block SetVCPFeature dquote backtick'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg "`SetVCPFeature(h, 0x60, 15)`"' } } }
    @{ n = 'bash block SetVCPFeature unquoted paren'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg SetVCPFeature(h, 0x60, 15) core/' } } }
    @{ n = 'bash block SetVCPFeature unclosed quote'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg "SetVCPFeature(h, 0x60, 15) core/' } } }
    @{ n = 'bash block agent-desktop no app';   b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot' } } }
    @{ n = 'bash block agent-desktop other app'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot --app notepad.exe' } } }
    @{ n = 'bash block agent-desktop headed';   b = $true;  j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot --app sysvane-ui.exe --headed' } } }
    @{ n = 'bash block agent-desktop close-app'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop close-app --app sysvane-ui.exe' } } }
    @{ n = 'bash block agent-desktop launch calc'; b = $true; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop launch calc.exe' } } }
    @{ n = 'bash allow git status';             b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'git status' } } }
    @{ n = 'bash allow rg SetVCPFeature';       b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg -n SetVCPFeature core/' } } }
    @{ n = 'bash allow rg SetVCPFeature call';  b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'rg "SetVCPFeature(h, 0x60, 15)" core/' } } }
    @{ n = 'bash allow rg SetVCPFeature squote'; b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = "rg 'SetVCPFeature(h, 0x60, 15)' core/" } } }
    @{ n = 'bash allow grep SetVCPFeature call'; b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'grep "SetVCPFeature(h, 0x60, 15)" core/' } } }
    @{ n = 'bash allow git commit SetVCPFeature'; b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'git commit -m "Block SetVCPFeature(h, 0x60, v) in hook"' } } }
    @{ n = 'bash allow SetVCPFeature 0x10';     b = $false; j = @{ tool_name = 'PowerShell'; tool_input = @{ command = 'SetVCPFeature($h, 0x10, 50)' } } }
    @{ n = 'bash allow SetVCPFeature expr 4+12'; b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'SetVCPFeature(h, 4 + 12, 50)' } } }
    @{ n = 'bash allow ddc brightness';         b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'sysvane-ddc set 0x10 50' } } }
    @{ n = 'bash allow agent-desktop ui';       b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop snapshot --app sysvane-ui.exe' } } }
    @{ n = 'bash allow agent-desktop help';     b = $false; j = @{ tool_name = 'Bash'; tool_input = @{ command = 'agent-desktop --help' } } }
    # mcp__fastsh__*
    @{ n = 'fastsh run block ddc 0x60';         b = $true;  j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'sysvane-ddc set 0x60 15' } } }
    @{ n = 'fastsh run block SetVCPFeature';    b = $true;  j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'SetVCPFeature(h, 0x04, 1)' } } }
    @{ n = 'fastsh run block agent-desktop';    b = $true;  j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'agent-desktop snapshot' } } }
    @{ n = 'fastsh run allow cargo test';       b = $false; j = @{ tool_name = 'mcp__fastsh__run'; tool_input = @{ cmd = 'cargo test -p sysvane-core' } } }
    @{ n = 'fastsh batch cmds block 2nd';       b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('git status', 'sysvane-ddc set 0xD6 4') } } }
    @{ n = 'fastsh batch cmds single allow';    b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('git status') } } }
    @{ n = 'fastsh batch cmds single block';    b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('sysvane-ddc set 0x60 15') } } }
    @{ n = 'fastsh batch cmds allow';           b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cwd = 'C:\x'; cmds = @('git status', 'rg foo src/') } } }
    @{ n = 'fastsh batch cmds + null jobs allow'; b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cmds = @('git status'); jobs = $null } } }
    @{ n = 'fastsh batch null cmds + jobs allow'; b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cmds = $null; jobs = @(@{ cmd = 'git status' }) } } }
    @{ n = 'fastsh batch empty cmds + jobs allow'; b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cmds = @(); jobs = @(@{ cmd = 'git status' }) } } }
    @{ n = 'fastsh batch jobs single allow';    b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ jobs = @(@{ id = 'a'; cmd = 'git status' }) } } }
    @{ n = 'fastsh batch jobs block';           b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ jobs = @(@{ id = 'a'; cmd = 'git status' }, @{ id = 'b'; after = @('a'); cmd = 'agent-desktop snapshot --app notepad' }) } } }
    @{ n = 'fastsh batch jobs allow';           b = $false; j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ jobs = @(@{ id = 'a'; cmd = 'git status' }, @{ id = 'b'; after = @('a'); cmd = 'cargo fmt --all -- --check' }) } } }
    @{ n = 'fastsh batch both block in job';    b = $true;  j = @{ tool_name = 'mcp__fastsh__run_batch'; tool_input = @{ cmds = @('git status'); jobs = @(@{ cmd = 'set_vcp 0x60 15' }) } } }
    @{ n = 'fastsh session start block';        b = $true;  j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'start'; cmd = 'agent-desktop press --headed' } } }
    @{ n = 'fastsh session start allow';        b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'start'; cmd = 'powershell -NoProfile'; input = $null } } }
    @{ n = 'fastsh session write block';        b = $true;  j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'write'; id = 's1'; input = "echo hi`r`nsysvane-ddc set 0x60 15`r`n" } } }
    @{ n = 'fastsh session write block cr';     b = $true;  j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'write'; id = 's1'; input = "echo hi`ragent-desktop snapshot" } } }
    @{ n = 'fastsh session write allow';        b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'write'; id = 's1'; input = "git status`n" } } }
    @{ n = 'fastsh session write empty allow';  b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'write'; id = 's1'; input = '' } } }
    @{ n = 'fastsh session read allow';         b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'read'; id = 's1'; cmd = $null; input = $null } } }
    @{ n = 'fastsh session kill allow';         b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'kill'; id = 's1' } } }
    @{ n = 'fastsh session list allow';         b = $false; j = @{ tool_name = 'mcp__fastsh__session'; tool_input = @{ action = 'list' } } }
)
foreach ($tc in $claudeCases) {
    Add-Claude $tc.n ($tc.j | ConvertTo-Json -Depth 6 -Compress) $tc.b
}

$badCases = @(
    @{ n = 'fail-closed empty stdin';            raw = '' }
    @{ n = 'fail-closed invalid json';           raw = '{broken' }
    @{ n = 'fail-closed json array';             raw = '[]' }
    @{ n = 'fail-closed missing tool_input';     raw = '{"tool_name":"Bash"}' }
    @{ n = 'fail-closed bash non-string cmd';    raw = '{"tool_name":"Bash","tool_input":{"command":123}}' }
    @{ n = 'fail-closed fastsh run missing cmd'; raw = '{"tool_name":"mcp__fastsh__run","tool_input":{"cwd":"C:\\x"}}' }
    @{ n = 'fail-closed fastsh run bad type';    raw = '{"tool_name":"mcp__fastsh__run","tool_input":{"cmd":["ls"]}}' }
    @{ n = 'fail-closed fastsh dup key case';    raw = '{"tool_name":"mcp__fastsh__run","tool_input":{"cmd":"git status","CMD":"sysvane-ddc set 0x60 15"}}' }
    @{ n = 'fail-closed batch empty';            raw = '{"tool_name":"mcp__fastsh__run_batch","tool_input":{"cwd":"C:\\x"}}' }
    @{ n = 'fail-closed batch null+null';        raw = '{"tool_name":"mcp__fastsh__run_batch","tool_input":{"cmds":null,"jobs":null}}' }
    @{ n = 'fail-closed batch bad cmds item';    raw = '{"tool_name":"mcp__fastsh__run_batch","tool_input":{"cmds":["ls",42]}}' }
    @{ n = 'fail-closed batch job missing cmd';  raw = '{"tool_name":"mcp__fastsh__run_batch","tool_input":{"jobs":[{"id":"a"}]}}' }
    @{ n = 'fail-closed session bad action';     raw = '{"tool_name":"mcp__fastsh__session","tool_input":{"action":"eval","cmd":"ls"}}' }
    @{ n = 'fail-closed session write no input'; raw = '{"tool_name":"mcp__fastsh__session","tool_input":{"action":"write","id":"s1"}}' }
    @{ n = 'fail-closed unknown fastsh tool';    raw = '{"tool_name":"mcp__fastsh__future","tool_input":{"x":"ls"}}' }
)
foreach ($tc in $badCases) {
    Add-Claude $tc.n $tc.raw $true
}

$agyCases = @(
    @{ n = 'agy run_command block ddc';                 d = 'deny';  j = @{ toolCall = @{ name = 'run_command'; args = @{ CommandLine = 'sysvane-ddc set 0x60 15' } } } }
    @{ n = 'agy run_command allow git';                 d = 'allow'; j = @{ toolCall = @{ name = 'run_command'; args = @{ CommandLine = 'git status' } } } }
    @{ n = 'agy call_mcp_tool fastsh run block';        d = 'deny';  j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = @{ cmd = 'sysvane-ddc set 0xD6 4' } } } } }
    @{ n = 'agy call_mcp_tool fastsh run str block';    d = 'deny';  j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = '{"cmd":"agent-desktop snapshot"}' } } } }
    @{ n = 'agy call_mcp_tool fastsh batch block';      d = 'deny';  j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run_batch'; Arguments = @{ jobs = @(@{ cmd = 'SetVCPFeature(h, 0x60, 15)' }) } } } } }
    @{ n = 'agy call_mcp_tool fastsh batch null jobs';  d = 'allow'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run_batch'; Arguments = @{ cmds = @('git status'); jobs = $null } } } } }
    @{ n = 'agy call_mcp_tool fastsh session write block'; d = 'deny'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'session'; Arguments = @{ action = 'write'; id = 's1'; input = 'sysvane-ddc set 0x04 1' } } } } }
    @{ n = 'agy call_mcp_tool fastsh run allow';        d = 'allow'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = @{ cmd = 'git status' } } } } }
    @{ n = 'agy call_mcp_tool pane allow';              d = 'allow'; j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'pane'; ToolName = 'panes_list'; Arguments = @{} } } } }
    @{ n = 'agy call_mcp_tool fastsh bad args deny';    d = 'deny';  j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ServerName = 'fastsh'; ToolName = 'run'; Arguments = '{bad' } } } }
    @{ n = 'agy call_mcp_tool no server deny';          d = 'deny';  j = @{ toolCall = @{ name = 'call_mcp_tool'; args = @{ ToolName = 'run'; Arguments = @{ cmd = 'ls' } } } } }
)
foreach ($tc in $agyCases) {
    Add-Agy $tc.n ($tc.j | ConvertTo-Json -Depth 8 -Compress) $tc.d
}
Add-Agy 'agy call_mcp_tool pane case-colliding keys allow' '{"toolCall":{"name":"call_mcp_tool","args":{"ServerName":"pane","ToolName":"browser_evaluate","Arguments":{"a":1,"A":2}}}}' 'allow'
Add-Agy 'agy invalid json deny' '{broken' 'deny'
Add-Agy 'agy empty stdin deny' '' 'deny'

Write-Host "`n=== guard-monitor.ps1 ($($guardJobs.Count) cases, parallel x$Throttle) ==="
$pool = [runspacefactory]::CreateRunspacePool(1, $Throttle)
$pool.Open()
$handles = New-Object System.Collections.Generic.List[object]
$worker = {
    param($scriptPath, $tc)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = 'powershell.exe'
    $quoted = '"' + $scriptPath.Replace('"', '\"') + '"'
    $extra = if ($tc.Mode -eq 'agy') { @('-Format', 'agy') } else { @() }
    $psi.Arguments = ((@('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $quoted) + $extra) -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.EnvironmentVariables.Remove('SYSVANE_ALLOW_UNSAFE')
    $p = New-Object System.Diagnostics.Process
    $p.StartInfo = $psi
    [void]$p.Start()
    $p.StandardInput.Write($tc.Json)
    $p.StandardInput.Close()
    $stdout = $p.StandardOutput.ReadToEnd().Trim()
    $stderr = $p.StandardError.ReadToEnd().Trim()
    $p.WaitForExit()
    if ($tc.Mode -eq 'agy') {
        $decision = ''
        try { $decision = [string](($stdout | ConvertFrom-Json).decision) } catch { $decision = "<invalid json: $stdout>" }
        $ok = ($p.ExitCode -eq 0) -and ($decision -eq $tc.ExpectDecision)
        $detail = "expected exit 0 + decision='$($tc.ExpectDecision)', got exit $($p.ExitCode) decision='$decision' stderr='$stderr'"
    } else {
        if ($tc.ExpectBlock) {
            $ok = ($p.ExitCode -eq 2)
            $detail = "expected exit 2, got $($p.ExitCode) stdout='$stdout' stderr='$stderr'"
        } else {
            $ok = ($p.ExitCode -eq 0)
            $detail = "expected exit 0, got $($p.ExitCode) stderr='$stderr'"
        }
    }
    return [pscustomobject]@{ Name = $tc.Name; Ok = $ok; Detail = $detail }
}
try {
    foreach ($tc in $guardJobs) {
        $ps = [powershell]::Create()
        $ps.RunspacePool = $pool
        [void]$ps.AddScript($worker).AddArgument($GuardScript).AddArgument($tc)
        $handles.Add(@{ Ps = $ps; Ar = $ps.BeginInvoke() })
    }
    foreach ($h in $handles) {
        $res = $h.Ps.EndInvoke($h.Ar)[0]
        $h.Ps.Dispose()
        Record-Result $res.Name $res.Ok $res.Detail
    }
} finally {
    $pool.Close()
    $pool.Dispose()
}

if (-not $SkipLint) {
    Write-Host "`n=== lint-on-stop.ps1: untracked dirs, per-worktree stamp, UTF-8, D/R, subdir, EnterWorktree ==="
    $tmpBase = Join-Path ([System.IO.Path]::GetTempPath()) ("sysvane-hook-test-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    try {
        $wtA = Join-Path $tmpBase 'wt-a'
        $wtB = Join-Path $tmpBase 'wt-b'
        $fakeTemp = Join-Path $tmpBase 'tmp'
        $shimDir = Join-Path $tmpBase 'shim'
        New-Item -ItemType Directory -Force -Path $wtA, $fakeTemp, $shimDir | Out-Null
        Set-Content -Path (Join-Path $shimDir 'cargo.cmd') -Value "@echo off`r`necho FAKE_CARGO %*`r`nexit /b 1`r`n"
        Set-Content -Path (Join-Path $shimDir 'npx.cmd') -Value "@echo off`r`necho FAKE_NPX %*`r`nexit /b 1`r`n"
        $shimPath = "$shimDir;$($env:PATH)"

        Push-Location $wtA
        git init -q
        git config user.email 'test@example.com'
        git config user.name 'Test'
        Set-Content -Path (Join-Path $wtA 'Cargo.toml') -Value "[package]`nname = `"dummy`"`nversion = `"0.1.0`"`nedition = `"2024`"`n"
        New-Item -ItemType Directory -Force -Path (Join-Path $wtA 'src'), (Join-Path $wtA 'desktop\src') | Out-Null
        Set-Content -Path (Join-Path $wtA 'src\lib.rs') -Value "pub fn ok() {}`n"
        Set-Content -Path (Join-Path $wtA 'src\to_rename.rs') -Value "pub fn r() {}`n"
        Set-Content -Path (Join-Path $wtA 'src\to_delete.rs') -Value "pub fn d() {}`n"
        Set-Content -Path (Join-Path $wtA 'desktop\src\app.tsx') -Value "export const a = 1;`n"
        git add -A
        git commit -q -m "init"
        git worktree add -q -b wt-b $wtB
        Pop-Location

        # 1. Clean pass in wt-a creates per-worktree stamp, NOT %TEMP%\sysvane-lint.stamp.
        $tempStamp = Join-Path $fakeTemp 'sysvane-lint.stamp'
        $rClean = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $shimPath }
        $gitDirA = (git -C $wtA rev-parse --git-dir).Trim()
        if (-not [System.IO.Path]::IsPathRooted($gitDirA)) { $gitDirA = Join-Path $wtA $gitDirA }
        $stampA = Join-Path $gitDirA 'sysvane-lint.stamp'
        Record-Result 'lint clean pass exits 0' ($rClean.ExitCode -eq 0) "exit=$($rClean.ExitCode) stderr=$($rClean.StdErr)"
        Record-Result 'lint creates per-worktree stamp in wt-a git dir' (Test-Path -LiteralPath $stampA) "missing $stampA"
        Record-Result 'lint does not create shared %TEMP% stamp' (-not (Test-Path -LiteralPath $tempStamp)) "created $tempStamp"

        # 2. Untracked file in brand-new dir in wt-b detected even with older mtime than wt-a stamp.
        $nestedDir = Join-Path $wtB 'src\newdir'
        New-Item -ItemType Directory -Force -Path $nestedDir | Out-Null
        $nestedRs = Join-Path $nestedDir 'bad.rs'
        Set-Content -Path $nestedRs -Value "pub fn   bad( ){   let x=1;}`n"
        (Get-Item -LiteralPath $nestedRs).LastWriteTime = (Get-Date).AddSeconds(-10)
        Start-Sleep -Milliseconds 100
        if (Test-Path -LiteralPath $stampA) { (Get-Item -LiteralPath $stampA).LastWriteTime = Get-Date }
        Set-Content -Path $tempStamp -Value ''
        $rB = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtB; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint detects untracked file in new dir despite newer wt-a/TEMP stamp' (($rB.ExitCode -eq 2) -and ($rB.StdErr -match 'FAKE_CARGO fmt')) "exit=$($rB.ExitCode) stderr=$($rB.StdErr)"

        # 3. Antigravity Stop format emits decision=continue on failure.
        $agyStop = (@{ workspacePaths = @($wtB); terminationReason = 'NO_TOOL_CALL'; continuationActive = $false } | ConvertTo-Json -Compress)
        $rAgy = Invoke-Hook -scriptPath $LintScript -stdinText $agyStop -extraArgs @('-Format', 'agy') -envOverride @{ TEMP = $fakeTemp; PATH = $shimPath }
        $agyDecision = ''
        try { $agyDecision = [string](($rAgy.StdOut | ConvertFrom-Json).decision) } catch { $agyDecision = "<invalid: $($rAgy.StdOut)>" }
        Record-Result 'lint agy format returns decision=continue on failure' (($rAgy.ExitCode -eq 0) -and ($agyDecision -eq 'continue')) "exit=$($rAgy.ExitCode) decision='$agyDecision'"

        # 4. Vietnamese filename (both default quotePath and core.quotePath=false).
        $vnFile = Join-Path $wtA 'src\tệp_tiếng_việt.rs'
        Set-Content -Path $vnFile -Value "pub fn vn() {}`n"
        $rVn1 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint detects Vietnamese path (default quotePath)' (($rVn1.ExitCode -eq 2) -and ($rVn1.StdErr -match 'FAKE_CARGO')) "exit=$($rVn1.ExitCode) stderr=$($rVn1.StdErr)"
        git -C $wtA config core.quotePath false
        $rVn2 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $shimPath }
        git -C $wtA config --unset core.quotePath
        Record-Result 'lint detects Vietnamese path (quotePath=false)' (($rVn2.ExitCode -eq 2) -and ($rVn2.StdErr -match 'FAKE_CARGO')) "exit=$($rVn2.ExitCode) stderr=$($rVn2.StdErr)"
        Remove-Item -Force -LiteralPath $vnFile

        # 5. git mv keeping older mtime triggers lint; does NOT loop once clean pass records it.
        Push-Location $wtA
        git mv 'src/to_rename.rs' 'src/renamed_file.rs'
        Pop-Location
        (Get-Item -LiteralPath (Join-Path $wtA 'src\renamed_file.rs')).LastWriteTime = (Get-Date).AddSeconds(-60)
        $rMv1 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint detects git mv with older mtime' (($rMv1.ExitCode -eq 2) -and ($rMv1.StdErr -match 'FAKE_CARGO')) "exit=$($rMv1.ExitCode) stderr=$($rMv1.StdErr)"

        # Also test rename .rs -> .bak
        Push-Location $wtA
        git mv 'src/renamed_file.rs' 'src/renamed_file.bak'
        Pop-Location
        $rMvBak = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint detects git mv .rs -> .bak' (($rMvBak.ExitCode -eq 2) -and ($rMvBak.StdErr -match 'FAKE_CARGO')) "exit=$($rMvBak.ExitCode) stderr=$($rMvBak.StdErr)"
        Push-Location $wtA
        git reset --hard -q HEAD
        Pop-Location

        # 6. Deleted tracked .rs triggers lint; then with passing cargo, 2nd stop does NOT re-run cargo!
        Remove-Item -Force -LiteralPath (Join-Path $wtA 'src\to_delete.rs')
        $rDel = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint detects deleted tracked .rs' (($rDel.ExitCode -eq 2) -and ($rDel.StdErr -match 'FAKE_CARGO')) "exit=$($rDel.ExitCode) stderr=$($rDel.StdErr)"

        $okShimDir = Join-Path $tmpBase 'shim-ok'
        New-Item -ItemType Directory -Force -Path $okShimDir | Out-Null
        $logFile = Join-Path $tmpBase 'cargo-del.log'
        Set-Content -Path (Join-Path $okShimDir 'cargo.cmd') -Value "@echo off`r`necho OK_CARGO %* >> `"$logFile`"`r`nexit /b 0`r`n"
        $okPath = "$okShimDir;$($env:PATH)"
        $rDelOk1 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $okPath }
        $calls1 = if (Test-Path -LiteralPath $logFile) { (Get-Content -LiteralPath $logFile).Count } else { 0 }
        $rDelOk2 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $okPath }
        $calls2 = if (Test-Path -LiteralPath $logFile) { (Get-Content -LiteralPath $logFile).Count } else { 0 }
        Record-Result 'lint deleted .rs does not re-lint forever after clean pass' (($rDelOk1.ExitCode -eq 0) -and ($rDelOk2.ExitCode -eq 0) -and ($calls1 -gt 0) -and ($calls2 -eq $calls1)) "c1=$calls1 c2=$calls2"
        git -C $wtA checkout -- 'src/to_delete.rs'

        # 7. Subdirectory as CLAUDE_PROJECT_DIR / workspacePaths[0]
        Start-Sleep -Milliseconds 50
        Set-Content -Path (Join-Path $wtA 'desktop\src\app.tsx') -Value "export const a = 2;`n"
        $rSubC = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = (Join-Path $wtA 'desktop'); TEMP = $fakeTemp; PATH = $shimPath }
        $agySub = (@{ workspacePaths = @((Join-Path $wtA 'desktop')); terminationReason = 'NO_TOOL_CALL'; continuationActive = $false } | ConvertTo-Json -Compress)
        $rSubA = Invoke-Hook -scriptPath $LintScript -stdinText $agySub -extraArgs @('-Format', 'agy') -envOverride @{ TEMP = $fakeTemp; PATH = $shimPath }
        $subADec = ''
        try { $subADec = [string](($rSubA.StdOut | ConvertFrom-Json).decision) } catch { $subADec = "<invalid: $($rSubA.StdOut)>" }
        Record-Result 'lint works from desktop/ subdir (claude)' (($rSubC.ExitCode -eq 2) -and ($rSubC.StdErr -match 'FAKE_NPX')) "exit=$($rSubC.ExitCode) stderr=$($rSubC.StdErr)"
        Record-Result 'lint works from desktop/ subdir (agy)' (($rSubA.ExitCode -eq 0) -and ($subADec -eq 'continue')) "exit=$($rSubA.ExitCode) decision='$subADec'"
        git -C $wtA checkout -- 'desktop/src/app.tsx'

        # 8. Claude EnterWorktree: CLAUDE_PROJECT_DIR=wt-a clean, payload.cwd=wt-b dirty.
        $rEw = Invoke-Hook -scriptPath $LintScript -stdinText (@{ cwd = $wtB } | ConvertTo-Json -Compress) -envOverride @{ CLAUDE_PROJECT_DIR = $wtA; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint prefers payload.cwd for Claude EnterWorktree' (($rEw.ExitCode -eq 2) -and ($rEw.StdErr -match 'FAKE_CARGO')) "exit=$($rEw.ExitCode) stderr=$($rEw.StdErr)"

        # 9. Stamp timestamp is captured BEFORE lint runs (file touched during lint is NOT masked).
        $wtC = Join-Path $tmpBase 'wt-c'
        git -C $wtA worktree add -q -b wt-c $wtC
        $slowShim = Join-Path $tmpBase 'shim-slow'
        New-Item -ItemType Directory -Force -Path $slowShim | Out-Null
        $cLib = Join-Path $wtC 'src\lib.rs'
        Set-Content -Path (Join-Path $slowShim 'cargo.cmd') -Value "@echo off`r`npowershell -NoProfile -Command `"Start-Sleep -Milliseconds 300; Set-Content -LiteralPath '$cLib' -Value 'pub fn during() {}'`"`r`nexit /b 0`r`n"
        Set-Content -Path $cLib -Value "pub fn before() {}`n"
        $rMid = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtC; TEMP = $fakeTemp; PATH = "$slowShim;$($env:PATH)" }
        $rAfter = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtC; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint captures stamp before lint (mid-run edit caught)' (($rMid.ExitCode -eq 0) -and ($rAfter.ExitCode -eq 2)) "mid=$($rMid.ExitCode) after=$($rAfter.ExitCode)"

        # 10. RM file edited a SECOND time must still trigger lint (mtime check must not be skipped).
        $wtD = Join-Path $tmpBase 'wt-d'
        git -C $wtA worktree add -q -b wt-d $wtD
        $rmOkShim = Join-Path $tmpBase 'shim-rm-ok'
        New-Item -ItemType Directory -Force -Path $rmOkShim | Out-Null
        Set-Content -Path (Join-Path $rmOkShim 'cargo.cmd') -Value "@echo off`r`nexit /b 0`r`n"
        $rmOkPath = "$rmOkShim;$($env:PATH)"
        Push-Location $wtD
        git mv 'src/to_rename.rs' 'src/rm_second.rs'
        Pop-Location
        $rmFile = Join-Path $wtD 'src\rm_second.rs'
        $rRm1 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtD; TEMP = $fakeTemp; PATH = $rmOkPath }
        Start-Sleep -Milliseconds 50
        Set-Content -Path $rmFile -Value "pub fn edit1() {}`n"
        $rRm2 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtD; TEMP = $fakeTemp; PATH = $rmOkPath }
        Start-Sleep -Milliseconds 50
        Set-Content -Path $rmFile -Value "pub fn   edit2( ){`n"
        $rRm3 = Invoke-Hook -scriptPath $LintScript -stdinText '{}' -envOverride @{ CLAUDE_PROJECT_DIR = $wtD; TEMP = $fakeTemp; PATH = $shimPath }
        Record-Result 'lint detects 2nd edit on RM file' (($rRm1.ExitCode -eq 0) -and ($rRm2.ExitCode -eq 0) -and ($rRm3.ExitCode -eq 2) -and ($rRm3.StdErr -match 'FAKE_CARGO')) "r1=$($rRm1.ExitCode) r2=$($rRm2.ExitCode) r3=$($rRm3.ExitCode) err=$($rRm3.StdErr)"
    } finally {
        if (Test-Path -LiteralPath $tmpBase) {
            Remove-Item -Recurse -Force -LiteralPath $tmpBase -ErrorAction SilentlyContinue
        }
    }
}

$swTotal.Stop()
Write-Host ("`nSummary: {0} passed, {1} failed ({2:N1}s)" -f $passed, $failed, $swTotal.Elapsed.TotalSeconds)
if ($failed -gt 0) { exit 1 }
exit 0
