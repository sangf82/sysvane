# PostToolUse (Claude Code + Antigravity): format a Rust file after edits/writes. Never blocks.
param(
    [ValidateSet('claude', 'agy')]
    [string]$Format = 'claude'
)

function Emit-Done {
    if ($Format -eq 'agy') {
        [Console]::Out.WriteLine('{}')
    }
    exit 0
}

try {
    $raw = [Console]::In.ReadToEnd()
    if ([string]::IsNullOrWhiteSpace($raw)) { Emit-Done }
    $payload = $raw | ConvertFrom-Json
} catch {
    Emit-Done
}

$file = ''
if ($payload.toolCall -and $payload.toolCall.args) {
    if ($payload.toolCall.args.Path) { $file = [string]$payload.toolCall.args.Path }
    elseif ($payload.toolCall.args.TargetFile) { $file = [string]$payload.toolCall.args.TargetFile }
    elseif ($payload.toolCall.args.path) { $file = [string]$payload.toolCall.args.path }
} elseif ($payload.tool_input -and $payload.tool_input.file_path) {
    $file = [string]$payload.tool_input.file_path
}

if ($file -and -not [System.IO.Path]::IsPathRooted($file) -and $payload.cwd) {
    $file = Join-Path ([string]$payload.cwd) $file
}

if ($file -like '*.rs' -and (Test-Path -LiteralPath $file)) {
    rustfmt --edition 2024 $file 2>$null | Out-Null
}

Emit-Done
