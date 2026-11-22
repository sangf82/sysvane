# PostToolUse for Antigravity: format a Rust file after edit_file or write_file. Never blocks.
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

[Console]::Out.WriteLine('{}')
exit 0
