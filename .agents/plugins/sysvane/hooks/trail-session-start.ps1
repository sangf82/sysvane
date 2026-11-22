# SessionStart hook for Antigravity: bridge .trail/hook.cjs session-start context into injectSteps.
try {
    $raw = [Console]::In.ReadToEnd()
    $payload = if ([string]::IsNullOrWhiteSpace($raw)) { $null } else { $raw | ConvertFrom-Json }
} catch {
    [Console]::Out.WriteLine('{}')
    exit 0
}

$repoRoot = $null
if ($payload -and $payload.workspacePaths -and $payload.workspacePaths.Count -gt 0) {
    $repoRoot = [string]$payload.workspacePaths[0]
} elseif ($payload -and $payload.cwd) {
    $repoRoot = [string]$payload.cwd
} else {
    $repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..\..')).Path
}

$hookJs = Join-Path $repoRoot '.trail\hook.cjs'
if (-not (Test-Path -LiteralPath $hookJs)) {
    [Console]::Out.WriteLine('{}')
    exit 0
}

$nodeCmd = Get-Command node -ErrorAction SilentlyContinue
if (-not $nodeCmd) {
    [Console]::Out.WriteLine('{}')
    exit 0
}

try {
    $env:CLAUDE_PROJECT_DIR = $repoRoot
    $out = '{}' | & $nodeCmd.Source $hookJs session-start 2>$null | Out-String
    if ([string]::IsNullOrWhiteSpace($out)) {
        [Console]::Out.WriteLine('{}')
        exit 0
    }
    $parsed = $out | ConvertFrom-Json
    $ctx = $null
    if ($parsed.hookSpecificOutput -and $parsed.hookSpecificOutput.additionalContext) {
        $ctx = [string]$parsed.hookSpecificOutput.additionalContext
    } elseif ($parsed.additional_context) {
        $ctx = [string]$parsed.additional_context
    }
    if ([string]::IsNullOrWhiteSpace($ctx)) {
        [Console]::Out.WriteLine('{}')
        exit 0
    }
    $result = @{
        injectSteps = @(
            @{
                systemMessage = @{
                    systemMessage = $ctx
                }
            }
        )
    }
    [Console]::Out.WriteLine(($result | ConvertTo-Json -Depth 5 -Compress))
} catch {
    [Console]::Out.WriteLine('{}')
}
exit 0
