<#
One read of the fan chip (NCT6701D) through PawnIO on the ASUS TUF GAMING B850M-PLUS WIFI. The read
itself is SysVane's own code (core/src/modules/fan/lpc.rs, run by lpc/probe.rs); this script builds
it, asks for administrator rights once, pauses AsusFanControlService for under a minute and always
starts it again.

  tools\fan-probe.ps1 -DryRun              prints what would be done; touches nothing
  tools\fan-probe.ps1 -SelfTest            checks restore, hang and stop with a fake chip and service
  tools\fan-probe.ps1 -OutDir <folder>     the real read
  -Unlock                                 if the monitor is locked (CR 0x28 bit 4), opens it for the
                                          read and puts the register back
#>
[CmdletBinding()]
param(
    [string]$OutDir,
    [switch]$DryRun,
    [switch]$SelfTest,
    [switch]$Unlock,
    # Internal: the roles this script starts itself in, and the reader it built before elevating.
    [ValidateSet('Main', 'Watchdog', 'TestParent')][string]$Role = 'Main',
    [int]$ParentPid,
    [string]$Exe,
    [string]$ExeSha,
    [switch]$FileService,
    [switch]$Pause
)
$ErrorActionPreference = 'Stop'

$Service = 'AsusFanControlService'
$Board = 'TUF GAMING B850M-PLUS WIFI'
$Root = Split-Path $PSScriptRoot
$Module = Join-Path $Root 'core\assets\pawnio\LpcIO.bin'
$ProbeTest = 'modules::fan::lpc::probe::probe_chip'
# Channel, tachometer high byte, duty, mode (bank << 8 | index). The same rows as lpc.rs and probe.rs.
$Channels = @(
    @(0, 0x4B0, 0x001, 0x102, 'CHA_FAN1'), @(1, 0x4B2, 0x003, 0x202, 'CPU_FAN'),
    @(2, 0x4B4, 0x011, 0x302, 'CHA_FAN2'), @(3, 0x4B6, 0x013, 0x802, 'CHA_FAN3'),
    @(6, 0x4CC, 0x029, 0xB02, 'AIO_PUMP'),
    @(4, 0x4B8, 0x015, 0x902, 'channel 4 (recorded only)'), @(5, 0x4BA, 0x017, 0xA02, 'channel 5 (recorded only)')
)

# Seconds. The reader stops itself at $ChildLimit. Stopping, reading and waiting out a stuck reader take
# at most 52; the watchdog starts the service if we are still not done.
$StopLimit = 15
$ChildLimit = 20
$ReadLimit = 25
$SettleLimit = 7    # for the reader to finish its current register
$HangGrace = 5      # extra wait when it had to be killed: a driver call may still be running
$WatchdogLimit = 55
$StartLimit = 30
$HotCelsius = 85

# Programs that read the fan chip's registers themselves: with one running, stop before anything.
$Blockers = 'HWiNFO*', 'FanControl', 'LibreHardwareMonitor*', 'OpenHardwareMonitor*', 'AIDA64*', 'SIV*'
# Recorded, not stopped.
$Watched = 'AsusFanControlService', 'atkexComSvc', 'ArmouryCrate.Service', 'argus-admin', 'argus-service'

# ---- Service and machine access, replaceable by the self-test ----
$script:SvcStatus = { $s = Get-Service -Name $Service -ErrorAction SilentlyContinue; if ($s) { "$($s.Status)" } else { 'Absent' } }
$script:SvcStop = { (Get-Service -Name $Service).Stop() }
$script:SvcStart = { (Get-Service -Name $Service).Start() }

function Wait-Status([string]$Wanted, [int]$Seconds) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ((& $script:SvcStatus) -ne $Wanted) {
        if ($clock.Elapsed.TotalSeconds -ge $Seconds) { return $false }
        Start-Sleep -Milliseconds 200
    }
    $true
}

# Brings the service back to Running, also from a stop that is still under way.
function Restore-FanService([int]$Seconds = $StartLimit) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $status = & $script:SvcStatus
        if ($status -eq 'Running') { return $true }
        if ($status -eq 'Stopped') { try { & $script:SvcStart } catch { Write-Warning "start: $_" } }
        Start-Sleep -Milliseconds 500
    } while ($clock.Elapsed.TotalSeconds -lt $Seconds)
    (& $script:SvcStatus) -eq 'Running'
}

# A service that lives in a file, for the self-test and the processes it starts.
function Add-Log([string]$Line) { [IO.File]::AppendAllText((Join-Path $OutDir 'calls.log'), "$Line`n") }
function Use-FileService {
    $script:SvcStatus = { "$(Get-Content -LiteralPath (Join-Path $OutDir 'service.txt'))".Trim() }
    $script:SvcStop = { Set-Content -LiteralPath (Join-Path $OutDir 'service.txt') 'Stopped' }
    $script:SvcStart = { Add-Log 'START'; Set-Content -LiteralPath (Join-Path $OutDir 'service.txt') 'Running' }
}

# Starts the service once the parent is gone or late, but not while its reader is still in a call.
function Invoke-Watchdog([int]$Parent, [int]$Seconds) {
    Wait-Process -Id $Parent -Timeout $Seconds -ErrorAction SilentlyContinue
    try {
        $readers = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$Parent AND Name LIKE 'sysvane-probe%'" -OperationTimeoutSec 5)
        foreach ($reader in $readers) {
            # Without a parent the reader touches nothing more, so it ends with its current register.
            Wait-Process -Id $reader.ProcessId -Timeout $SettleLimit -ErrorAction SilentlyContinue
            if (Get-Process -Id $reader.ProcessId -ErrorAction SilentlyContinue) {
                # The parent that would warn is gone. Written first; a failure here must not delay the start.
                if ($Unlock) {
                    try {
                        Set-Content -LiteralPath (Join-Path $OutDir 'WARNING-chip-may-be-unlocked.txt') `
                            "$(Get-Date -Format o) The reader had to be killed while -Unlock was in use. The fan chip may still be UNLOCKED. Shut the PC down (not Restart), wait a few seconds, then start it."
                    }
                    catch { Write-Warning "warning file: $_" }
                }
                Stop-Process -Id $reader.ProcessId -Force -ErrorAction SilentlyContinue
                Start-Sleep $HangGrace
            }
        }
    }
    catch { Start-Sleep $SettleLimit }
    # Long: a stop that hangs must still be followed by a start.
    Restore-FanService 600 | Out-Null
}

function Get-CpuTemp {
    # From the running SysVane core, if there is one. Reading the data pipe sends nothing.
    try {
        $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', 'sysvane-core', [IO.Pipes.PipeDirection]::In)
        try {
            $pipe.Connect(500)
            $line = [IO.StreamReader]::new($pipe).ReadLineAsync()
            if (-not $line.Wait(2000)) { return $null }
            ($line.Result | ConvertFrom-Json).temps | Where-Object kind -eq 'cpu' | Select-Object -First 1 -ExpandProperty celsius
        }
        finally { $pipe.Dispose() }
    }
    catch { $null }
}

function ConvertTo-Arguments([string[]]$Items) {
    ($Items | ForEach-Object { if ($_ -match '\s') { '"' + $_.TrimEnd('\') + '"' } else { $_ } }) -join ' '
}

function Get-Sha([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

# The test build of the core, copied aside so nothing rebuilds it while it is in use. Needs no rights.
function Build-Reader([string]$Folder) {
    $ErrorActionPreference = 'Continue'
    $lines = & cargo test --manifest-path (Join-Path $Root 'Cargo.toml') -p sysvane-core --no-run --message-format=json
    if ($LASTEXITCODE) { throw 'cargo could not build the reader' }
    $built = $lines | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'sysvane-core' -and $_.executable -and $_.profile.test } |
        Select-Object -Last 1
    if (-not $built) { throw 'cargo built no test executable' }
    $copy = Join-Path $Folder 'sysvane-probe.exe'
    Copy-Item -LiteralPath $built.executable -Destination $copy -Force -ErrorAction Stop
    $copy
}

function Start-Probe([string]$Folder, [string]$Fake) {
    $start = [Diagnostics.ProcessStartInfo]::new($Exe)
    $start.Arguments = "--ignored --exact $ProbeTest --test-threads=1"
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.EnvironmentVariables['SYSVANE_PROBE_OUT'] = Join-Path $Folder 'probe.json'
    $start.EnvironmentVariables['SYSVANE_PROBE_STOP'] = Join-Path $Folder 'stop'
    $start.EnvironmentVariables['SYSVANE_PROBE_PARENT'] = "$PID"
    $start.EnvironmentVariables['SYSVANE_PROBE_SECONDS'] = "$ChildLimit"
    $start.EnvironmentVariables.Remove('SYSVANE_PROBE_FAKE')
    $start.EnvironmentVariables.Remove('SYSVANE_PROBE_UNLOCK')
    if ($Unlock) { $start.EnvironmentVariables['SYSVANE_PROBE_UNLOCK'] = '1' }
    if ($Fake) { $start.EnvironmentVariables['SYSVANE_PROBE_FAKE'] = $Fake }
    [Diagnostics.Process]::Start($start)
}

# A hidden process with its own console, so closing our window does not take it down.
function Get-WatchdogArguments([string[]]$Extra = @()) {
    $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath,
        '-Role', 'Watchdog', '-ParentPid', "$PID", '-OutDir', $OutDir) + $Extra
    if ($Unlock) { $arguments += '-Unlock' }
    ConvertTo-Arguments $arguments
}

function Start-Watchdog([string[]]$Extra = @()) {
    $arguments = Get-WatchdogArguments $Extra
    Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList $arguments -WindowStyle Hidden | Out-Null
}

# Runs the reader. However this function is left (end, time limit, hot CPU, error, Ctrl+C), the reader
# has ended before the caller starts the service again.
function Invoke-Probe([string]$Folder, [int]$Seconds, [string]$Fake, [scriptblock]$Temperature) {
    $stopFile = Join-Path $Folder 'stop'
    Remove-Item -LiteralPath $stopFile, (Join-Path $Folder 'probe.json') -ErrorAction SilentlyContinue
    $child = Start-Probe $Folder $Fake
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $temps = @()
    $outcome = 'finished'
    try {
        while (-not $child.WaitForExit(500)) {
            $t = & $Temperature
            if ($null -ne $t) { $temps += $t }
            if ($null -ne $t -and $t -ge $HotCelsius) { $outcome = "stopped: CPU at $t C"; break }
            if ($clock.Elapsed.TotalSeconds -ge $Seconds) { $outcome = "stopped: no end after $Seconds s"; break }
        }
    }
    finally {
        $hung = $false
        if (-not $child.HasExited) {
            # A full disk must not keep us from killing the reader below.
            try { Set-Content -LiteralPath $stopFile 'stop' } catch { Write-Warning "stop file: $_" }
            if (-not $child.WaitForExit($SettleLimit * 1000)) {
                $child.Kill()
                $child.WaitForExit(2000) | Out-Null
                $hung = $true
            }
        }
        Remove-Item -LiteralPath $stopFile -ErrorAction SilentlyContinue
        if ($hung) {
            Write-Warning 'The reader had to be killed. Restart Windows when convenient.'
            Start-Sleep $HangGrace
        }
    }
    # A reader that outlived Kill has no exit code; asking must not cost us the `hung` note.
    $exit = if ($child.HasExited) { $child.ExitCode } else { $null }
    @{ outcome = $outcome; hung = $hung; exitCode = $exit; cpuCelsius = $temps }
}

# Stop, read, and start again whatever happens. A service that was not running is left alone.
function Invoke-PausedRead([scriptblock]$Read, [scriptblock]$Watch) {
    $result = [ordered]@{ serviceBefore = (& $script:SvcStatus); stoppedSeconds = 0; serviceAfter = $null; read = $null; error = $null }
    $pause = $result.serviceBefore -eq 'Running'
    $clock = [Diagnostics.Stopwatch]::new()
    try {
        if ($pause) {
            & $Watch
            $clock.Start()
            & $script:SvcStop
            if (-not (Wait-Status 'Stopped' $StopLimit)) { throw "$Service did not stop in $StopLimit s; nothing was read" }
        }
        elseif ($result.serviceBefore -ne 'Stopped' -and $result.serviceBefore -ne 'Absent') {
            throw "$Service is $($result.serviceBefore); try again later"
        }
        $result.read = & $Read
    }
    catch { $result.error = "$_" }
    finally {
        if ($pause -and -not (Restore-FanService)) {
            Write-Warning "$Service is NOT running. Start it: Start-Service $Service (or restart Windows)."
        }
        if ($pause) { $result.stoppedSeconds = [math]::Round($clock.Elapsed.TotalSeconds, 1) }
        $result.serviceAfter = & $script:SvcStatus
    }
    $result
}

# True when the reader unlocked the monitor and did not confirm that it locked it again.
function Test-LeftUnlocked($Probe) { [bool]($Probe.unlock -and $Probe.unlock.relocked -ne $true) }

# ---- Dry run ----
function Show-Plan {
    'Dry run: nothing below is executed. No build, no elevation, no PawnIO, no port, no service change.'
    "1. Build the reader (cargo test --no-run), copy it to the result folder, record its SHA-256 and the commit."
    '2. Ask for administrator rights once.'
    "3. Pause $Service if running (stop limit ${StopLimit}s, reader limit ${ReadLimit}s, watchdog ${WatchdogLimit}s), then start it."
    '4. Load LpcIO.bin (only if its SHA-256 matches) and select slot 0 (ports 0x2E/0x2F).'
    '5. Enter configuration mode (0x2E <- 0x87, 0x87); read 0x20 (id); select device 0x0B (0x07 <- 0x0B);'
    '   read 0x30 (enabled), 0x28 (lock), 0x60 twice (address), 0x64 twice (recorded only); leave (0x2E <- 0xAA).'
    '   An id of 0xFFFF is asked exactly once more, one second later, with the same steps.'
    '   Only for an id of 0xD806, enabled, unlocked, at 0x0290: ioctl_find_bars (the module selects every'
    '   device in turn). Otherwise the values are recorded and nothing else happens.'
    if ($Unlock) {
        '-Unlock: if, and only if, everything else passes and CR 0x28 bit 4 is set, write CR 0x28 with that bit cleared,'
        '   read it back, read the fans, then write the value found before and read it back (also after an error,'
        '   a time limit, the service starting or this script dying). A killed reader leaves it unlocked; if the watchdog'
        '   killed it, a WARNING file is written in the result folder.'
    }
    else { 'Without -Unlock a locked monitor (CR 0x28 bit 4) is recorded and not opened.' }
    '6. Three passes. Ports: index 0x295, data 0x296; bank register 0x4E. Each pass notes the index and bank'
    '   before and after, and puts them back.'
    foreach ($c in $Channels) {
        '   {0,-26} tach 0x{1:X3} 0x{2:X3}  duty 0x{3:X3}  mode 0x{4:X3}' -f $c[4], $c[1], ($c[1] + 1), $c[2], $c[3]
    }
    "Writes, all of them: configuration mode in/out, device select, index port, bank$(if ($Unlock) { ', CR 0x28' }). Before every register the"
    "reader checks that $Service is still stopped."
}

# ---- Self-test ----
function Invoke-SelfTest {
    $script:failures = 0
    function Check([string]$What, [bool]$Ok) {
        if ($Ok) { "ok   $What" } else { $script:failures++; "FAIL $What" }
    }
    $folder = Join-Path ([IO.Path]::GetTempPath()) "fan selftest $PID"
    New-Item -ItemType Directory -Force $folder | Out-Null
    $OutDir = $folder
    $Exe = Build-Reader $folder
    $log = Join-Path $folder 'calls.log'
    function Get-Log { if (Test-Path -LiteralPath $log) { @(Get-Content -LiteralPath $log) } else { @() } }
    function Wait-Log([string]$Line, [int]$Count) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while (@(Get-Log | Where-Object { $_ -eq $Line }).Count -lt $Count -and $clock.Elapsed.TotalSeconds -lt 30) { Start-Sleep -Milliseconds 100 }
    }
    # Nothing starts after the service is started, and every call that had started had ended.
    function Test-NoOverlap {
        $lines = Get-Log
        $at = [array]::IndexOf($lines, 'START')
        if ($at -lt 0) { Write-Host "     the service was never started; $($lines.Count) log lines"; return $false }
        $before = @($lines | Select-Object -First $at)
        $after = @($lines | Select-Object -Skip ($at + 1))
        $good = @($before -eq 'begin').Count -ge 3 -and @($before -eq 'begin').Count -eq @($before -eq 'end').Count -and
            @($after -eq 'begin').Count -eq 0
        # A failure here must be explainable from the output alone.
        if (-not $good) {
            Write-Host "     before start: $(@($before -eq 'begin').Count) begin, $(@($before -eq 'end').Count) end; after: $(@($after -eq 'begin').Count) begin"
        }
        $good
    }
    function Read-Probe { Get-Content -Raw -LiteralPath (Join-Path $folder 'probe.json') | ConvertFrom-Json }
    function Reset-Service([string]$Status = 'Running') {
        Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
        Set-Content -LiteralPath (Join-Path $folder 'service.txt') $Status
    }
    try {
        Use-FileService
        Reset-Service
        $r = Invoke-PausedRead { throw 'boom' } {}
        Check 'a failing read still restarts the service' ($r.serviceAfter -eq 'Running' -and $r.error -match 'boom')

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'ok' { $null } } {}
        $p = Read-Probe
        Check 'a good read: config, 3 passes of 7 channels, position restored, service back' ($p.status -eq 'complete' -and
            $p.config.chipId -eq '0xd806' -and @($p.passes).Count -eq 3 -and @($p.passes[0].headers).Count -eq 7 -and
            $p.passes[0].headers[1].rpm -eq 1000 -and $p.passes[2].before.bank -eq $p.passes[2].after.bank -and
            $p.passes[2].before.index -eq $p.passes[2].after.index -and $r.serviceAfter -eq 'Running')
        Check 'the reader reads the channels this script lists' (($p.passes[0].headers.channel -join ',') -eq (($Channels | ForEach-Object { $_[0] }) -join ','))
        $source = (Get-Content -Raw -LiteralPath (Join-Path $Root 'core\src\modules\fan\lpc.rs'), (Join-Path $Root 'core\src\modules\fan\lpc\probe.rs')) -join ''
        Check 'its registers are the ones in the source' (@($Channels | Where-Object { $source -notmatch ('\({0}, 0x{1:X3}, 0x{2:X3}, 0x{3:X3}\)' -f $_[0], $_[1], $_[2], $_[3]) }).Count -eq 0)

        Reset-Service
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $r = Invoke-PausedRead { Invoke-Probe $folder 4 'hang' { $null } } {}
        Check 'a stuck driver call: reader killed, waited out, service restarted' ($r.read.outcome -like 'stopped*' -and $r.read.hung -and $r.serviceAfter -eq 'Running' -and $clock.Elapsed.TotalSeconds -lt 30)

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'slow' { if (@(Get-Log).Count -ge 14) { 90 } } } {}
        Check 'a hot CPU ends the read, with no access overlapping the start' ($r.read.outcome -like '*CPU at 90*' -and -not $r.read.hung -and (Test-NoOverlap))

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'slow' { if (@(Get-Log).Count -ge 14) { throw 'interrupted' } } } {}
        Check 'Ctrl+C (an interrupted parent): no access overlaps the start' ($r.error -match 'interrupted' -and (Test-NoOverlap))

        Reset-Service
        $parent = [Diagnostics.Process]::Start((Get-Process -Id $PID).Path, (ConvertTo-Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass',
                    '-File', $PSCommandPath, '-Role', 'TestParent', '-OutDir', $folder, '-Exe', $Exe)))
        Wait-Log 'begin' 7
        $parent.Kill()
        Wait-Log 'START' 1
        Start-Sleep 2
        Check 'a killed parent: the watchdog starts the service after the last access' (Test-NoOverlap)

        Reset-Service 'Stopped'
        $reader = Start-Probe $folder 'slow'
        Wait-Log 'begin' 7
        & $script:SvcStart
        $reader.WaitForExit(20000) | Out-Null
        $lines = Get-Log
        $late = @($lines | Select-Object -Skip ([array]::IndexOf($lines, 'START') + 1))
        Check 'no register is read once another program has started the service' (@($late -eq 'begin').Count -eq 0 -and (Read-Probe).status -like 'stopped*')

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'locked' { $null } } {}
        $p = Read-Probe
        Check 'a locked chip: every configuration value kept, no register read' ($p.status -like 'failed*locked' -and
            $p.config.lockRegister -eq '0x0013' -and $p.config.base -eq '0x0290' -and $p.config.monitorEnable -eq '0x0001' -and @($p.passes).Count -eq 0 -and $null -eq $p.unlock -and (Get-Log) -notcontains 'relock')

        $Unlock = $true
        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'locked' { $null } } {}
        $p = Read-Probe
        Check '-Unlock, locked chip: opened, read, locked again, other bits kept' ($p.status -eq 'complete' -and @($p.passes).Count -eq 3 -and
            $p.passes[0].headers[1].rpm -eq 1000 -and $p.unlock.before -eq '0x0013' -and $p.unlock.afterUnlock -eq '0x0003' -and
            $p.unlock.afterRelock -eq '0x0013' -and $p.unlock.relocked -eq $true -and -not (Test-LeftUnlocked $p))

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'ok' { $null } } {}
        $p = Read-Probe
        Check '-Unlock, chip not locked: the lock register is not written' ($p.status -eq 'complete' -and $null -eq $p.unlock -and (Get-Log) -notcontains 'relock')

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'stuck-lock' { $null } } {}
        $p = Read-Probe
        Check '-Unlock, lock does not open: stop, no fan read' ($p.status -like 'failed*did not unlock' -and @($p.passes).Count -eq 0 -and $p.unlock.relocked -eq $true)

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'relock-fails' { $null } } {}
        $p = Read-Probe
        Check '-Unlock, lock cannot be put back: reported as an error' ($p.status -like 'failed*NOT locked again*' -and $p.unlock.relocked -eq $false -and (Test-LeftUnlocked $p))

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'slow-locked' { if (@(Get-Log).Count -ge 14) { 90 } } } {}
        Check '-Unlock, time or heat limit midway: locked again before the service starts' ((Read-Probe).unlock.relocked -eq $true -and
            [array]::IndexOf((Get-Log), 'relock') -ge 0 -and [array]::IndexOf((Get-Log), 'relock') -lt [array]::IndexOf((Get-Log), 'START'))

        Reset-Service
        $parent = [Diagnostics.Process]::Start((Get-Process -Id $PID).Path, (ConvertTo-Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass',
                    '-File', $PSCommandPath, '-Role', 'TestParent', '-OutDir', $folder, '-Exe', $Exe, '-Unlock')))
        Wait-Log 'begin' 7
        $parent.Kill()
        Wait-Log 'START' 1
        Start-Sleep 2
        Check '-Unlock, parent killed: locked again before the service starts' ((Test-NoOverlap) -and (Read-Probe).unlock.relocked -eq $true -and
            [array]::IndexOf((Get-Log), 'relock') -ge 0 -and [array]::IndexOf((Get-Log), 'relock') -lt [array]::IndexOf((Get-Log), 'START'))

        Reset-Service 'Stopped'
        $reader = Start-Probe $folder 'slow-locked'
        Wait-Log 'begin' 7
        & $script:SvcStart
        $reader.WaitForExit(20000) | Out-Null
        $p = Read-Probe
        Check '-Unlock, service started by another program: stops and locks again' ($p.status -like 'stopped*' -and $p.unlock.relocked -eq $true -and
            [array]::IndexOf((Get-Log), 'relock') -gt [array]::IndexOf((Get-Log), 'START'))
        $warning = Join-Path $folder 'WARNING-chip-may-be-unlocked.txt'
        Check '-Unlock: the watchdog is told the result folder and the flag' ((Get-WatchdogArguments) -match '-OutDir .*fan selftest.* -Unlock$')
        # This process stands in for the parent, so the watchdog finds the reader that is its child.
        Reset-Service 'Stopped'
        $reader = Start-Probe $folder 'hang-locked'
        Wait-Log 'begin' 1
        Invoke-Watchdog $PID 1
        Check '-Unlock, watchdog kills a stuck reader: warning file written, service started' ($reader.HasExited -and (Test-Path -LiteralPath $warning) -and
            (Read-Probe).unlock.relocked -eq $false -and (& $script:SvcStatus) -eq 'Running')
        Remove-Item -LiteralPath $warning -ErrorAction SilentlyContinue

        $Unlock = $false
        Reset-Service 'Stopped'
        $reader = Start-Probe $folder 'hang'
        Wait-Log 'begin' 1
        Invoke-Watchdog $PID 1
        Check 'without -Unlock a killed reader leaves no warning file' ($reader.HasExited -and -not (Test-Path -LiteralPath $warning))

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'zero' { $null } } {}
        $p = Read-Probe
        Check 'all zeros: raw bytes kept, nothing decoded' (@($p.passes).Count -eq 3 -and
            @($p.passes[0].headers | Where-Object { $null -ne $_.rpm -or $null -ne $_.dutyPercent -or $null -ne $_.mode }).Count -eq 0)

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'closed' { $null } } {}
        $p = Read-Probe
        Check 'an id of 0xFFFF: asked twice, both possibilities named, no register read' ($p.status -like 'failed*wrong configuration slot, or configuration mode*' -and
            $p.firstAttempt.chipId -eq '0xffff' -and $p.config.chipId -eq '0xffff' -and @($p.passes).Count -eq 0)

        Reset-Service
        $r = Invoke-PausedRead { Invoke-Probe $folder 30 'closed-once' { $null } } {}
        $p = Read-Probe
        Check 'an id of 0xFFFF once: the retry reads' ($p.status -eq 'complete' -and $p.firstAttempt.chipId -eq '0xffff' -and
            $p.config.chipId -eq '0xd806' -and $p.config.base0x64 -eq '0x0000' -and @($p.passes).Count -eq 3)

        Reset-Service 'Stopped'
        $r = Invoke-PausedRead { 'read' } { throw 'no watchdog expected' }
        Check 'a service that was stopped stays stopped' ($r.serviceAfter -eq 'Stopped' -and $r.read -eq 'read' -and (Get-Log).Count -eq 0)

        $gone = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList '-NoProfile -Command exit' -WindowStyle Hidden -PassThru
        $gone.WaitForExit()
        Reset-Service 'Stopped'
        Invoke-Watchdog $gone.Id 10
        Check 'the watchdog restarts the service when the parent is gone' ((& $script:SvcStatus) -eq 'Running')
    }
    finally {
        Start-Sleep 1
        Remove-Item -Recurse -Force -LiteralPath $folder -ErrorAction SilentlyContinue
    }
    if ($script:failures) { exit 1 }
}

# ---- Entry ----
if ($Role -eq 'Watchdog') {
    if ($FileService) { Use-FileService }
    Invoke-Watchdog $ParentPid $WatchdogLimit; exit 0
}
if ($Role -eq 'TestParent') {
    # Self-test only: the parent that gets killed.
    Use-FileService
    & $script:SvcStop
    Start-Watchdog @('-FileService')
    Invoke-Probe $OutDir 30 $(if ($Unlock) { 'slow-locked' } else { 'slow' }) { $null } | Out-Null
    exit 0
}
if ($DryRun) { Show-Plan; exit 0 }
if ($SelfTest) { Invoke-SelfTest; exit 0 }

if (-not $OutDir) { Write-Error 'Give -OutDir <folder> for the result, or -DryRun / -SelfTest.' }
$OutDir = (New-Item -ItemType Directory -Force -Path $OutDir).FullName
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

# Build before asking for rights, so the service never waits for cargo.
if (-not $Exe) {
    $dirty = & git -C $Root status --porcelain -- core wire Cargo.toml Cargo.lock tools
    if ($LASTEXITCODE -or $dirty) { Write-Warning 'Uncommitted changes: the reader must be the committed one. Nothing was done.'; exit 3 }
    'Building the reader...'
    $Exe = Build-Reader $OutDir
    $ExeSha = Get-Sha $Exe
}
if (-not $admin) {
    $arguments = ConvertTo-Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath,
        '-OutDir', $OutDir, '-Exe', $Exe, '-ExeSha', $ExeSha, '-Pause')
    if ($Unlock) { $arguments += ' -Unlock' }
    try { $elevated = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList $arguments -Verb RunAs -PassThru }
    catch { 'Administrator rights were not granted; nothing was done.'; exit 2 }
    $elevated.WaitForExit()
    "Finished. Results are in $OutDir"
    exit $elevated.ExitCode
}

$code = 0
try {
    if ((Get-Sha $Exe) -ne $ExeSha) { throw "$Exe changed after it was built; nothing was done" }
    $bios = Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\BIOS'
    $report = [ordered]@{
        started = (Get-Date).ToString('o')
        board = "$($bios.BaseBoardProduct)".Trim()
        bios = "$($bios.BIOSVersion)".Trim()
        commit = "$(& git -c "safe.directory=$($Root -replace '\\', '/')" -C $Root rev-parse HEAD)"
        readerSha256 = $ExeSha
        lpcioSha256 = Get-Sha $Module
        unlock = [bool]$Unlock
        processes = @(Get-Process | Where-Object { $Watched -contains $_.ProcessName } | ForEach-Object ProcessName | Sort-Object -Unique)
        blockers = @(Get-Process | Where-Object { $n = $_.ProcessName; $Blockers | Where-Object { $n -like $_ } } | ForEach-Object ProcessName | Sort-Object -Unique)
        cpuCelsiusBefore = Get-CpuTemp
        run = $null
        probe = $null
    }
    Write-Host "Board $($report.board), BIOS $($report.bios)."
    if ($report.board -ne $Board) { $report.run = 'not run: another board'; $code = 3 }
    elseif ($report.blockers) { $report.run = 'not run: close these first'; $code = 3; Write-Warning "Close these and run again: $($report.blockers -join ', ')" }
    elseif ($null -ne $report.cpuCelsiusBefore -and $report.cpuCelsiusBefore -ge $HotCelsius - 10) { $report.run = 'not run: CPU too warm'; $code = 3; Write-Warning 'The CPU is warm. Wait for it to cool and run again.' }
    else {
        Write-Host "Pausing $Service and reading (under a minute). Do not restart or sleep the PC."
        $report.run = Invoke-PausedRead { Invoke-Probe $OutDir $ReadLimit '' { Get-CpuTemp } } { Start-Watchdog }
        if ($report.run.error) { $code = 1 }
    }
    $probeFile = Join-Path $OutDir 'probe.json'
    if (Test-Path -LiteralPath $probeFile) {
        # A reader killed while writing leaves half a file: keep it, and still save the rest.
        try {
            $report.probe = Get-Content -Raw -LiteralPath $probeFile | ConvertFrom-Json
            Remove-Item -LiteralPath $probeFile
        }
        catch { $report.probeUnreadable = "$probeFile : $_" }
    }
    if ($report.probe.status -ne 'complete' -and -not $code) { $code = 1 }
    if ((Test-LeftUnlocked $report.probe) -or ($Unlock -and $report.run.read.hung)) {
        $code = 1
        Write-Warning 'The fan chip may still be UNLOCKED. Shut the PC down (not Restart), wait a few seconds, then start it.'
    }
    $file = Join-Path $OutDir ('fan-probe-{0:yyyyMMdd-HHmmss}.json' -f (Get-Date))
    $report | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $file -Encoding UTF8
    Write-Host "Service: $(& $script:SvcStatus). Read: $($report.probe.status). Saved $file"
}
catch { Write-Warning "$_"; $code = 1 }
if ($Pause) { Read-Host 'Press Enter to close' | Out-Null }
exit $code
