# PreToolUse guard (Claude Code + Antigravity): block DDC/CI commands that can black out or
# reset a monitor, and keep agent-desktop on the SysVane window. A guardrail, not a security boundary.
# Fails closed on unreadable/malformed payloads or unknown fastsh tool shapes.
param(
    [ValidateSet('claude', 'agy')]
    [string]$Format = 'claude'
)

$ErrorActionPreference = 'Stop'

function Emit-Allow {
    if ($Format -eq 'agy') {
        [Console]::Out.WriteLine('{"decision":"allow"}')
    }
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

function Stop-Unsafe([string]$reason) {
    Emit-Deny $reason 'No write was sent. Set SYSVANE_ALLOW_UNSAFE=1 only if the user accepts losing the display.'
}

function Stop-Desktop([string]$reason) {
    Emit-Deny $reason 'agent-desktop may only operate SysVane, without physical input. See AGENTS.md.'
}

function Stop-Unreadable([string]$reason) {
    Emit-Deny "unreadable tool payload ($reason); refusing to fail open." 'No command was executed.'
}

function Test-Prop($obj, [string]$name) {
    if ($null -eq $obj) { return $false }
    return ($null -ne $obj.PSObject.Properties[$name])
}

function Get-Prop($obj, [string]$name) {
    if (-not (Test-Prop $obj $name)) { return $null }
    $v = $obj.PSObject.Properties[$name].Value
    # Preserve single-element arrays instead of letting PowerShell unroll them to scalars.
    if ($v -is [System.Array]) { return ,$v }
    return $v
}

function Test-Object($obj) {
    return ($null -ne $obj -and $obj -is [System.Management.Automation.PSCustomObject])
}

function Extract-FastshCommands([string]$subTool, $inputObj) {
    if (-not (Test-Object $inputObj)) {
        Stop-Unreadable "fastsh '$subTool' arguments must be an object"
    }
    $cmds = New-Object System.Collections.Generic.List[string]
    switch ($subTool.ToLowerInvariant()) {
        'run' {
            if (-not (Test-Prop $inputObj 'cmd')) {
                Stop-Unreadable "fastsh 'run' missing 'cmd'"
            }
            $val = Get-Prop $inputObj 'cmd'
            if ($val -isnot [string] -or [string]::IsNullOrWhiteSpace($val)) {
                Stop-Unreadable "fastsh 'run' field 'cmd' must be a non-empty string"
            }
            $cmds.Add($val)
        }
        'run_batch' {
            $hasCmds = Test-Prop $inputObj 'cmds' -and ($null -ne (Get-Prop $inputObj 'cmds'))
            $hasJobs = Test-Prop $inputObj 'jobs' -and ($null -ne (Get-Prop $inputObj 'jobs'))
            if (-not $hasCmds -and -not $hasJobs) {
                Stop-Unreadable "fastsh 'run_batch' requires 'cmds' or 'jobs'"
            }
            if ($hasCmds) {
                $arr = Get-Prop $inputObj 'cmds'
                if ($arr -isnot [System.Array]) {
                    Stop-Unreadable "fastsh 'run_batch' field 'cmds' must be an array of strings"
                }
                foreach ($item in $arr) {
                    if ($item -isnot [string]) {
                        Stop-Unreadable "fastsh 'run_batch' element in 'cmds' must be a string"
                    }
                    $cmds.Add($item)
                }
            }
            if ($hasJobs) {
                $arr = Get-Prop $inputObj 'jobs'
                if ($arr -isnot [System.Array]) {
                    Stop-Unreadable "fastsh 'run_batch' field 'jobs' must be an array of objects"
                }
                foreach ($job in $arr) {
                    if (-not (Test-Object $job) -or -not (Test-Prop $job 'cmd')) {
                        Stop-Unreadable "fastsh 'run_batch' job must be an object with 'cmd'"
                    }
                    $jc = Get-Prop $job 'cmd'
                    if ($jc -isnot [string]) {
                        Stop-Unreadable "fastsh 'run_batch' job field 'cmd' must be a string"
                    }
                    $cmds.Add($jc)
                }
            }
            if ($cmds.Count -eq 0) {
                Stop-Unreadable "fastsh 'run_batch' contains no commands"
            }
        }
        'session' {
            if (-not (Test-Prop $inputObj 'action')) {
                Stop-Unreadable "fastsh 'session' missing 'action'"
            }
            $action = Get-Prop $inputObj 'action'
            if ($action -isnot [string]) {
                Stop-Unreadable "fastsh 'session' field 'action' must be a string"
            }
            $act = $action.ToLowerInvariant()
            if ($act -eq 'start') {
                if (-not (Test-Prop $inputObj 'cmd')) {
                    Stop-Unreadable "fastsh 'session' start missing 'cmd'"
                }
                $sc = Get-Prop $inputObj 'cmd'
                if ($sc -isnot [string] -or [string]::IsNullOrWhiteSpace($sc)) {
                    Stop-Unreadable "fastsh 'session' start field 'cmd' must be a non-empty string"
                }
                $cmds.Add($sc)
            } elseif ($act -eq 'write') {
                if (-not (Test-Prop $inputObj 'input')) {
                    Stop-Unreadable "fastsh 'session' write missing 'input'"
                }
                $si = Get-Prop $inputObj 'input'
                if ($si -isnot [string]) {
                    Stop-Unreadable "fastsh 'session' write field 'input' must be a string"
                }
                $cmds.Add($si)
            } elseif ($act -in @('read', 'kill', 'list')) {
                # Non-executing actions; still inspect cmd/input if unexpectedly populated.
            } else {
                Stop-Unreadable "fastsh 'session' unknown action '$action'"
            }
            foreach ($extra in @('cmd', 'input')) {
                if (Test-Prop $inputObj $extra) {
                    $ev = Get-Prop $inputObj $extra
                    if ($null -ne $ev) {
                        if ($ev -isnot [string]) {
                            Stop-Unreadable "fastsh 'session' field '$extra' must be a string or null"
                        }
                        if (-not $cmds.Contains($ev)) { $cmds.Add($ev) }
                    }
                }
            }
        }
        default {
            Stop-Unreadable "unknown fastsh tool '$subTool'"
        }
    }
    return ,$cmds.ToArray()
}

function Extract-GenericCommands($inputObj) {
    $cmds = New-Object System.Collections.Generic.List[string]
    $foundAny = $false
    foreach ($field in @('CommandLine', 'command', 'cmd', 'input')) {
        if (Test-Prop $inputObj $field) {
            $v = Get-Prop $inputObj $field
            if ($null -ne $v) {
                $foundAny = $true
                if ($v -isnot [string]) {
                    Stop-Unreadable "field '$field' must be a string"
                }
                $cmds.Add($v)
            }
        }
    }
    if (Test-Prop $inputObj 'cmds' -and ($null -ne (Get-Prop $inputObj 'cmds'))) {
        $foundAny = $true
        $arr = Get-Prop $inputObj 'cmds'
        if ($arr -isnot [System.Array]) {
            Stop-Unreadable "field 'cmds' must be an array of strings"
        }
        foreach ($item in $arr) {
            if ($item -isnot [string]) { Stop-Unreadable "element in 'cmds' must be a string" }
            $cmds.Add($item)
        }
    }
    if (Test-Prop $inputObj 'jobs' -and ($null -ne (Get-Prop $inputObj 'jobs'))) {
        $foundAny = $true
        $arr = Get-Prop $inputObj 'jobs'
        if ($arr -isnot [System.Array]) {
            Stop-Unreadable "field 'jobs' must be an array of objects"
        }
        foreach ($job in $arr) {
            if (-not (Test-Object $job) -or -not (Test-Prop $job 'cmd')) {
                Stop-Unreadable "element in 'jobs' must be an object with 'cmd'"
            }
            $jc = Get-Prop $job 'cmd'
            if ($jc -isnot [string]) { Stop-Unreadable "job field 'cmd' must be a string" }
            $cmds.Add($jc)
        }
    }
    if (-not $foundAny) {
        $action = Get-Prop $inputObj 'action'
        if ($action -is [string] -and $action.ToLowerInvariant() -in @('read', 'kill', 'list')) {
            return ,@()
        }
        Stop-Unreadable 'no recognized command field found'
    }
    return ,$cmds.ToArray()
}

function Test-CommandSafety([string]$cmd) {
    if ([string]::IsNullOrWhiteSpace($cmd)) { return }
    $c = $cmd.ToLowerInvariant()

    # Command position only (start, after ; & | ( quote, CR/LF or -command), so prose in a heredoc does not trip it.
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

    # Direct Win32 dxva2 SetVCPFeature(handle, code, value) calls (hex 0x04/05/06/08/60/C6/D6 or decimal 4/5/6/8/96/198/214).
    if ($c -match '\bsetvcpfeature\s*\(\s*[^,]+,\s*(?:\([^)]+\)\s*|c_u?byte\s*\(\s*)?(0x0*(?:[4568]|60|[cd]6)|4|5|6|8|96|198|214)\b') {
        Stop-Unsafe 'direct Win32 SetVCPFeature writes to unsafe VCP codes are disabled.'
    }

    if ($c -match 'apply-(dual|profile)' -and $c -match '--include-input') {
        Stop-Unsafe 'profile input switching is disabled during development.'
    }
}

try {
    $raw = [Console]::In.ReadToEnd()
    if ([string]::IsNullOrWhiteSpace($raw)) {
        Stop-Unreadable 'empty stdin'
    }
    $payload = $raw | ConvertFrom-Json
} catch {
    Stop-Unreadable 'invalid JSON'
}

if (-not (Test-Object $payload)) {
    Stop-Unreadable 'payload must be a JSON object'
}

if ($env:SYSVANE_ALLOW_UNSAFE -eq '1') { Emit-Allow }

$commands = @()

if (Test-Prop $payload 'toolCall') {
    $tc = Get-Prop $payload 'toolCall'
    if (-not (Test-Object $tc) -or -not (Test-Prop $tc 'args')) {
        Stop-Unreadable 'toolCall must be an object with args'
    }
    $tcArgs = Get-Prop $tc 'args'
    if (-not (Test-Object $tcArgs)) {
        Stop-Unreadable 'toolCall.args must be an object'
    }
    $tcName = ''
    if (Test-Prop $tc 'name' -and ($null -ne (Get-Prop $tc 'name'))) {
        $tcName = [string](Get-Prop $tc 'name')
    }
    if ($tcName -eq 'call_mcp_tool') {
        $server = Get-Prop $tcArgs 'ServerName'
        if ($server -isnot [string] -or [string]::IsNullOrWhiteSpace($server)) {
            Stop-Unreadable 'call_mcp_tool missing ServerName'
        }
        if ($server.ToLowerInvariant() -ne 'fastsh') {
            Emit-Allow
        }
        $mcpTool = Get-Prop $tcArgs 'ToolName'
        if ($mcpTool -isnot [string] -or [string]::IsNullOrWhiteSpace($mcpTool)) {
            Stop-Unreadable 'call_mcp_tool for fastsh missing ToolName'
        }
        if (-not (Test-Prop $tcArgs 'Arguments')) {
            Stop-Unreadable 'call_mcp_tool for fastsh missing Arguments'
        }
        $mcpArgs = Get-Prop $tcArgs 'Arguments'
        if ($mcpArgs -is [string]) {
            try {
                if ([string]::IsNullOrWhiteSpace($mcpArgs)) {
                    Stop-Unreadable 'call_mcp_tool Arguments string is empty'
                }
                $mcpArgs = $mcpArgs | ConvertFrom-Json
            } catch {
                Stop-Unreadable 'call_mcp_tool Arguments string is invalid JSON'
            }
        }
        $commands = Extract-FastshCommands -subTool $mcpTool -inputObj $mcpArgs
    } elseif ($tcName -match '^mcp__fastsh__(.+)$') {
        $commands = Extract-FastshCommands -subTool $Matches[1] -inputObj $tcArgs
    } elseif ($tcName -eq 'run_command') {
        $cl = if (Test-Prop $tcArgs 'CommandLine') { Get-Prop $tcArgs 'CommandLine' } else { Get-Prop $tcArgs 'command' }
        if ($cl -isnot [string] -or [string]::IsNullOrWhiteSpace($cl)) {
            Stop-Unreadable 'run_command missing string CommandLine'
        }
        $commands = @($cl)
    } else {
        $commands = Extract-GenericCommands -inputObj $tcArgs
    }
} elseif (Test-Prop $payload 'tool_input') {
    $ti = Get-Prop $payload 'tool_input'
    if (-not (Test-Object $ti)) {
        Stop-Unreadable 'tool_input must be an object'
    }
    $tName = ''
    if (Test-Prop $payload 'tool_name' -and ($null -ne (Get-Prop $payload 'tool_name'))) {
        $tName = [string](Get-Prop $payload 'tool_name')
    }
    if ($tName -match '^mcp__fastsh__(.+)$') {
        $commands = Extract-FastshCommands -subTool $Matches[1] -inputObj $ti
    } elseif ($tName -in @('Bash', 'PowerShell')) {
        if (-not (Test-Prop $ti 'command')) {
            Stop-Unreadable "$tName missing 'command'"
        }
        $bc = Get-Prop $ti 'command'
        if ($bc -isnot [string] -or [string]::IsNullOrWhiteSpace($bc)) {
            Stop-Unreadable "$tName field 'command' must be a non-empty string"
        }
        $commands = @($bc)
    } else {
        $commands = Extract-GenericCommands -inputObj $ti
    }
} else {
    Stop-Unreadable 'missing toolCall and tool_input'
}

foreach ($cItem in $commands) {
    Test-CommandSafety $cItem
}

Emit-Allow
