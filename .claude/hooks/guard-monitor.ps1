# PreToolUse guard (Claude Code + Antigravity): block DDC/CI commands that can black out or
# reset a monitor, and keep agent-desktop on the SysVane window. A guardrail, not a security boundary.
# Fails closed on unreadable/malformed payloads or unknown fastsh tool shapes.
param(
    [ValidateSet('claude', 'agy')]
    [string]$Format = 'claude'
)

$ErrorActionPreference = 'Stop'

function Emit-Allow {
    if ($Format -eq 'agy') { [Console]::Out.WriteLine('{"decision":"allow"}') }
    exit 0
}

function Emit-Deny([string]$reason, [string]$hint = '') {
    if ($Format -eq 'agy') {
        $msg = "Blocked by .claude/hooks/guard-monitor.ps1: $reason"
        if ($hint) { $msg += " $hint" }
        [Console]::Out.WriteLine((@{ decision = 'deny'; reason = $msg } | ConvertTo-Json -Compress))
        exit 0
    }
    [Console]::Error.WriteLine("Blocked by .claude/hooks/guard-monitor.ps1: $reason")
    if ($hint) { [Console]::Error.WriteLine($hint) }
    exit 2
}

function Stop-Unsafe([string]$reason) { Emit-Deny $reason 'No write was sent. Set SYSVANE_ALLOW_UNSAFE=1 only if the user accepts losing the display.' }
function Stop-Desktop([string]$reason) { Emit-Deny $reason 'agent-desktop may only operate SysVane, without physical input. See AGENTS.md.' }
function Stop-Unreadable([string]$reason) { Emit-Deny "unreadable tool payload ($reason); refusing to fail open." 'No command was executed.' }

function Test-Dict($obj) {
    return ($null -ne $obj -and $obj -is [System.Collections.IDictionary])
}

# Case-insensitive lookup on a case-sensitive Dictionary; fails closed if two keys collide in case.
function Find-Entry($dict, [string]$name) {
    $found = $false
    $val = $null
    foreach ($k in $dict.Keys) {
        if ([string]::Equals([string]$k, $name, [System.StringComparison]::OrdinalIgnoreCase)) {
            if ($found) { Stop-Unreadable "ambiguous duplicate key '$name'" }
            $found = $true
            $val = $dict[$k]
        }
    }
    if (-not $found) { return @{ Found = $false; Value = $null } }
    return @{ Found = $true; Value = $val }
}

function Get-Field($dict, [string]$name) {
    $e = Find-Entry $dict $name
    if ($e.Value -is [System.Array]) { return ,$e.Value }
    return $e.Value
}

function Add-ArrayCommands([System.Collections.Generic.List[string]]$cmds, $dict, [string]$field) {
    $arr = Get-Field $dict $field
    if ($null -eq $arr) { return }
    if ($arr -isnot [System.Array]) {
        Stop-Unreadable "field '$field' must be an array"
    }
    foreach ($item in $arr) {
        if ($field -eq 'cmds') {
            if ($item -isnot [string]) { Stop-Unreadable "element in 'cmds' must be a string" }
            $cmds.Add($item)
        } else {
            if (-not (Test-Dict $item)) { Stop-Unreadable "job in 'jobs' must be an object with 'cmd'" }
            $e = Find-Entry $item 'cmd'
            if (-not $e.Found -or $e.Value -isnot [string]) { Stop-Unreadable "job field 'cmd' must be a string" }
            $cmds.Add($e.Value)
        }
    }
}

function Test-BatchCommands($dict) {
    $cmds = New-Object System.Collections.Generic.List[string]
    Add-ArrayCommands $cmds $dict 'cmds'
    Add-ArrayCommands $cmds $dict 'jobs'
    if ($cmds.Count -eq 0) { Stop-Unreadable "fastsh 'run_batch' contains no commands" }
    return ,$cmds.ToArray()
}

function Test-RequiredString($dict, [string]$field, [bool]$allowEmpty = $false) {
    $e = Find-Entry $dict $field
    if (-not $e.Found -or $e.Value -isnot [string]) { Stop-Unreadable "missing string '$field'" }
    if (-not $allowEmpty -and [string]::IsNullOrWhiteSpace($e.Value)) { Stop-Unreadable "field '$field' must be a non-empty string" }
    return $e.Value
}

function Extract-Commands([string]$toolName, $argsDict) {
    if (-not (Test-Dict $argsDict)) { Stop-Unreadable "arguments for '$toolName' must be an object" }
    switch ($toolName.ToLowerInvariant()) {
        { $_ -in @('bash', 'powershell') } { return ,@(Test-RequiredString $argsDict 'command') }
        'run_command' {
            $e = Find-Entry $argsDict 'CommandLine'
            if (-not $e.Found) { $e = Find-Entry $argsDict 'command' }
            if (-not $e.Found -or $e.Value -isnot [string] -or [string]::IsNullOrWhiteSpace($e.Value)) {
                Stop-Unreadable 'run_command missing string CommandLine'
            }
            return ,@($e.Value)
        }
        'mcp__fastsh__run' { return ,@(Test-RequiredString $argsDict 'cmd') }
        'mcp__fastsh__run_batch' { return ,(Test-BatchCommands $argsDict) }
        'mcp__fastsh__session' {
            $act = (Test-RequiredString $argsDict 'action').ToLowerInvariant()
            $cmds = New-Object System.Collections.Generic.List[string]
            if ($act -eq 'start') {
                $cmds.Add((Test-RequiredString $argsDict 'cmd'))
            } elseif ($act -eq 'write') {
                $cmds.Add((Test-RequiredString $argsDict 'input' $true))
            } elseif ($act -notin @('read', 'kill', 'list')) {
                Stop-Unreadable "fastsh 'session' unknown action '$act'"
            }
            foreach ($extra in @('cmd', 'input')) {
                $ev = Get-Field $argsDict $extra
                if ($null -ne $ev) {
                    if ($ev -isnot [string]) { Stop-Unreadable "fastsh 'session' field '$extra' must be a string or null" }
                    if (-not $cmds.Contains($ev)) { $cmds.Add($ev) }
                }
            }
            return ,$cmds.ToArray()
        }
        { $_ -like 'mcp__fastsh__*' } { Stop-Unreadable "unknown fastsh tool '$toolName'" }
        '' {
            # Synthetic payloads without tool_name / toolCall.name.
            $cmds = New-Object System.Collections.Generic.List[string]
            $foundAny = $false
            foreach ($f in @('CommandLine', 'command', 'cmd', 'input')) {
                $v = Get-Field $argsDict $f
                if ($null -ne $v) {
                    $foundAny = $true
                    if ($v -isnot [string]) { Stop-Unreadable "field '$f' must be a string" }
                    $cmds.Add($v)
                }
            }
            foreach ($f in @('cmds', 'jobs')) {
                if ($null -ne (Get-Field $argsDict $f)) {
                    $foundAny = $true
                    Add-ArrayCommands $cmds $argsDict $f
                }
            }
            if (-not $foundAny) {
                $act = Get-Field $argsDict 'action'
                if ($act -is [string] -and $act.ToLowerInvariant() -in @('read', 'kill', 'list')) { return ,@() }
                Stop-Unreadable 'no recognized command field found'
            }
            return ,$cmds.ToArray()
        }
        default { Stop-Unreadable "unrecognized tool '$toolName'" }
    }
}

# Only used to suppress the NEW SetVCPFeature rule on standalone read/commit commands with no
# shell chaining, subshells, redirects, flags that execute external programs, or unquoted '('.
# In Bash and PowerShell, double-quoted strings still expand $(...) and backticks, so those are
# rejected globally above the quote scan.
function Test-PlainReadOrCommit([string]$c) {
    if ($c -notmatch '^\s*(?:rg(?:\.exe)?|grep(?:\.exe)?|git(?:\.exe)?\s+(?:diff|log|show|commit))(?=\s|$)') { return $false }
    if ($c -match '[;|&`<>\r\n]' -or $c -match '\$\(') { return $false }
    if ($c -match '--(pre|pre-glob|ext-diff|textconv|pager|exec|command|filter|output)\b') { return $false }
    if ($c -match '^\s*git(?:\.exe)?\b' -and $c -match '(?<![a-z0-9-])-c\b') { return $false }
    $quote = ''
    foreach ($ch in $c.ToCharArray()) {
        if ($quote) {
            if ($ch -eq $quote) { $quote = '' }
        } elseif ($ch -eq '"' -or $ch -eq "'") {
            $quote = $ch
        } elseif ($ch -eq '(') {
            return $false
        }
    }
    if ($quote) { return $false }
    return $true
}

function Test-CommandSafety([string]$cmd) {
    if ([string]::IsNullOrWhiteSpace($cmd)) { return }
    $c = $cmd.ToLowerInvariant()

    # Pre-existing rules kept strictly unchanged (only CR added to separator class).
    if ($c -match '(^|[;&|(''"`\r\n]|-command|-c)\s*(&\s*)?agent-desktop(\.exe)?\b' -and $c -notmatch '--help') {
        if ($c -match '\b(close-app|batch|mcp|open-system-surface|clipboard-(get|set|clear)|list-notifications|dismiss-notification|dismiss-all-notifications|notification-action)\b') {
            Stop-Desktop 'this command reaches outside the SysVane window.'
        }
        if ($c -match '--(force|headed)\b') {
            Stop-Desktop '--force and --headed can send physical input to whatever has focus.'
        }
        $apps = [regex]::Matches($c, '--app[= ]+["'']?([^\s"'']+)')
        foreach ($app in $apps) {
            if ($app.Groups[1].Value -notmatch '^sysvane(-ui)?(\.exe)?$') {
                Stop-Desktop "--app $($app.Groups[1].Value) is not SysVane."
            }
        }
        if ($c -match '\b(snapshot|screenshot|find|press)\b' -and $apps.Count -eq 0 -and $c -notmatch '--root') {
            Stop-Desktop 'name the app with --app sysvane-ui.exe.'
        }
        if ($c -match '\blaunch\b' -and $c -notmatch '\blaunch\s+["'']?\S*sysvane-ui') {
            Stop-Desktop 'only sysvane-ui may be launched.'
        }
    }

    $isDdcCli = $c -match '\bsysvane-ddc\b' -or $c -match 'sysvane_ddc[./\\]cli'
    $isSet = $c -match '\bset(-value)?\b'

    if ($isDdcCli -and $isSet) {
        if ($c -match '0x0[4568]\b' -or $c -match '\bset(-value)?\s+(0x)?0[4568]\b') {
            Stop-Unsafe 'factory-reset codes 0x04/0x05/0x06/0x08 are disabled.'
        }
        if ($c -match '0x60\b' -or $c -match '\bset(-value)?\s+60\b') {
            Stop-Unsafe 'input-source writes (0x60) can black out the display.'
        }
        if ($c -match '0x(c6|d6)\b' -or $c -match '\bset(-value)?\s+(c6|d6)\b') {
            Stop-Unsafe 'power writes (0xC6/0xD6) can turn the display off.'
        }
        if ($c -match '--confirm-input') {
            Stop-Unsafe '--confirm-input allows an input switch that can black out the display.'
        }
    }

    if ($c -match 'monitorcontrol|set_vcp') {
        if ($c -match 'set_input_source|set_power_mode') {
            Stop-Unsafe 'direct input/power writes are disabled during development.'
        }
        if ($c -match 'set_vcp' -and $c -match '0x(60|c6|d6|0[4568])\b') {
            Stop-Unsafe 'direct writes to unsafe VCP codes are disabled.'
        }
    }

    # New rule: direct Win32 dxva2 SetVCPFeature(handle, code, value) calls.
    if (-not (Test-PlainReadOrCommit $c) -and $c -match '\bsetvcpfeature\s*\(\s*[^,]+,\s*(?:\([^)]+\)\s*|c_u?byte\s*\(\s*)?(0x0*(?:[4568]|60|[cd]6)|4|5|6|8|96|198|214)(?:u8|u16|u32|i32)?(?=\s*[,)])') {
        Stop-Unsafe 'direct Win32 SetVCPFeature writes to unsafe VCP codes are disabled.'
    }

    if ($c -match 'apply-(dual|profile)' -and $c -match '--include-input') {
        Stop-Unsafe 'profile input switching is disabled during development.'
    }
}

function Parse-JsonDict([string]$json, [string]$label) {
    try {
        $obj = $script:jsonSer.DeserializeObject($json)
    } catch {
        Stop-Unreadable "invalid JSON ($label)"
    }
    if (-not (Test-Dict $obj)) { Stop-Unreadable "$label must be a JSON object" }
    return $obj
}

Add-Type -AssemblyName System.Web.Extensions
$script:jsonSer = New-Object System.Web.Script.Serialization.JavaScriptSerializer
$script:jsonSer.MaxJsonLength = [int]::MaxValue

$raw = [Console]::In.ReadToEnd()
if ([string]::IsNullOrWhiteSpace($raw)) { Stop-Unreadable 'empty stdin' }
$payload = Parse-JsonDict $raw 'payload'

if ($env:SYSVANE_ALLOW_UNSAFE -eq '1') { Emit-Allow }

# Normalize Antigravity toolCall and Claude Code tool_input into one ($toolName, $argsDict) pair.
$tcEntry = Find-Entry $payload 'toolCall'
$tiEntry = Find-Entry $payload 'tool_input'

if ($tcEntry.Found) {
    $tc = $tcEntry.Value
    if (-not (Test-Dict $tc)) { Stop-Unreadable 'toolCall must be an object with args' }
    $argsEntry = Find-Entry $tc 'args'
    if (-not $argsEntry.Found -or -not (Test-Dict $argsEntry.Value)) { Stop-Unreadable 'toolCall.args must be an object' }
    $tcArgs = $argsEntry.Value
    $tcNameVal = Get-Field $tc 'name'
    $toolName = if ($null -ne $tcNameVal) { [string]$tcNameVal } else { '' }
    if ($toolName -eq 'call_mcp_tool') {
        $server = Get-Field $tcArgs 'ServerName'
        if ($server -isnot [string] -or [string]::IsNullOrWhiteSpace($server)) {
            Stop-Unreadable 'call_mcp_tool missing ServerName'
        }
        if ($server.ToLowerInvariant() -ne 'fastsh') { Emit-Allow }
        $mcpTool = Test-RequiredString $tcArgs 'ToolName'
        $mcpArgsEntry = Find-Entry $tcArgs 'Arguments'
        if (-not $mcpArgsEntry.Found) { Stop-Unreadable 'call_mcp_tool for fastsh missing Arguments' }
        $mcpArgs = $mcpArgsEntry.Value
        if ($mcpArgs -is [string]) {
            if ([string]::IsNullOrWhiteSpace($mcpArgs)) { Stop-Unreadable 'call_mcp_tool Arguments string is empty' }
            $mcpArgs = Parse-JsonDict $mcpArgs 'call_mcp_tool Arguments'
        }
        $toolName = "mcp__fastsh__$mcpTool"
        $argsDict = $mcpArgs
    } else {
        $argsDict = $tcArgs
    }
} elseif ($tiEntry.Found) {
    $argsDict = $tiEntry.Value
    $tnVal = Get-Field $payload 'tool_name'
    $toolName = if ($null -ne $tnVal) { [string]$tnVal } else { '' }
} else {
    Stop-Unreadable 'missing toolCall and tool_input'
}

foreach ($cItem in (Extract-Commands $toolName $argsDict)) {
    Test-CommandSafety $cItem
}

Emit-Allow
