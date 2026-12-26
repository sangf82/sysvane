<#
First read of the fan chip on the ASUS TUF GAMING B850M-PLUS WIFI, through the BIOS's ASUSManagement
WMI class. Read methods only. Pauses AsusFanControlService for under a minute and always starts it again.

  tools\fan-first-read.ps1 -DryRun                 prints every call; touches nothing
  tools\fan-first-read.ps1 -SelfTest               checks restore, hang and allow-list with fakes
  tools\fan-first-read.ps1 -OutDir <folder>        the real read (asks for administrator once)

The register and channel tables repeat core/src/modules/fan/asus.rs.
#>
[CmdletBinding()]
param(
    [string]$OutDir,
    [switch]$DryRun,
    [switch]$SelfTest,
    # Internal: the roles this script starts itself in.
    [ValidateSet('Main', 'Reader', 'Watchdog')][string]$Role = 'Main',
    [int]$ParentPid,
    [string]$Fake,
    [switch]$Pause
)
$ErrorActionPreference = 'Stop'

$Service = 'AsusFanControlService'
$Board = 'TUF GAMING B850M-PLUS WIFI'
$AllowedMethods = @('asio_hw_fun21', 'GetFanPolicy', 'GetManualFanCurve')
$IdRegisters = @(0x804F, 0x004F, 0x0058)
$Channels = @(
    @{ channel = 0; name = 'CHA_FAN1'; fanType = 1; tach = 0x4B0; duty = 0x001; mode = 0x102 }
    @{ channel = 1; name = 'CPU_FAN'; fanType = 0; tach = 0x4B2; duty = 0x003; mode = 0x202 }
    @{ channel = 2; name = 'CHA_FAN2'; fanType = 2; tach = 0x4B4; duty = 0x011; mode = 0x302 }
    @{ channel = 3; name = 'CHA_FAN3'; fanType = 3; tach = 0x4B6; duty = 0x013; mode = 0x802 }
    @{ channel = 6; name = 'AIO_PUMP'; fanType = 4; tach = 0x4CC; duty = 0x029; mode = 0xB02 }
)
$AllowedRegisters = $IdRegisters + @($Channels | ForEach-Object { $_.tach; $_.tach + 1; $_.duty; $_.mode })
$FanTypes = @(0, 1, 2, 3, 4)
$Passes = 3

# Seconds. Stop + read + start stays under 60; the watchdog starts the service if we are still not done.
$StopLimit = 15
$ReadLimit = 25
$WatchdogLimit = 45
$StartLimit = 30
$HotCelsius = 85

# Programs that read the fan chip's registers themselves: with one running, stop before anything.
$Blockers = 'HWiNFO*', 'FanControl', 'LibreHardwareMonitor*', 'OpenHardwareMonitor*', 'AIDA64*', 'SIV*'
# Recorded, not stopped. Evidence from this PC on 2026-12-26 (files and logs only).
$Watched = [ordered]@{
    'AsusFanControlService' = 'Reads and writes the chip through AsIO3 (its own log, NCT6701D); idle after boot and resume. Paused here.'
    'atkexComSvc'           = 'Binary names AsIO3 and Access_ISABUS: it can reach the chip. No periodic access seen in its log.'
    'ArmouryCrate.Service'  = 'Ships CPUID SDK and AsIO3 code that can reach the chip. Whether it polls is not known.'
    'argus-admin'           = 'Binary names PawnIO, no LpcIO module: no sign that it reads the fan chip.'
    'argus-service'         = 'Same as argus-admin.'
    'WinRing0x64'           = 'Driver running; no installed program found that names it. User unknown.'
    'CTIAIO'                = 'Driver running; named by the ENE RGB (RAM lighting) HAL, not by fan software.'
    'Asusgio3'              = 'AsIO3.sys, the driver the ASUS programs above use.'
}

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

function Invoke-Watchdog([int]$Parent, [int]$Seconds) {
    Wait-Process -Id $Parent -Timeout $Seconds -ErrorAction SilentlyContinue
    Restore-FanService 60 | Out-Null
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

function Start-Self([string[]]$Extra) {
    $start = [Diagnostics.ProcessStartInfo]::new((Get-Process -Id $PID).Path)
    $start.Arguments = ConvertTo-Arguments (@('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath) + $Extra)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    [Diagnostics.Process]::Start($start)
}

# A hidden process with its own console, so closing our window does not take it down.
function Start-Watchdog {
    $arguments = ConvertTo-Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath,
        '-Role', 'Watchdog', '-ParentPid', "$PID")
    Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList $arguments -WindowStyle Hidden | Out-Null
}

# Runs the reader in a child that is killed when it takes too long or the CPU gets hot.
function Invoke-Reader([string]$Folder, [int]$Seconds, [string]$FakeName, [scriptblock]$Temperature) {
    $extra = @('-Role', 'Reader', '-OutDir', $Folder, '-ParentPid', "$PID")
    if ($FakeName) { $extra += '-Fake', $FakeName }
    $child = Start-Self $extra
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $temps = @()
    $outcome = 'finished'
    while (-not $child.WaitForExit(500)) {
        $t = & $Temperature
        if ($null -ne $t) { $temps += $t }
        if ($null -ne $t -and $t -ge $HotCelsius) { $outcome = "killed: CPU at $t C" }
        elseif ($clock.Elapsed.TotalSeconds -ge $Seconds) { $outcome = "killed: no end after $Seconds s" }
        if ($outcome -ne 'finished') { $child.Kill(); $child.WaitForExit(2000) | Out-Null; break }
    }
    @{ outcome = $outcome; cpuCelsius = $temps }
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

# ---- Reader ----
$script:CimBios = {
    param($Method, $Arguments)
    $r = Invoke-CimMethod -InputObject $script:Instance -MethodName $Method -Arguments $Arguments -OperationTimeoutSec 5 -ErrorAction Stop
    $out = [ordered]@{}
    $r.PSObject.Properties | Where-Object Name -notin 'PSComputerName', 'ReturnValue' | ForEach-Object { $out[$_.Name] = $_.Value }
    $out
}

function Save-Reader {
    $script:Data | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $OutDir 'reader.json') -Encoding UTF8
}

# The only way to the BIOS.
function Invoke-Bios([string]$Method, [hashtable]$Arguments) {
    if ($AllowedMethods -cnotcontains $Method) { throw "$Method is not a read method" }
    if ($ParentPid -and -not (Get-Process -Id $ParentPid -ErrorAction SilentlyContinue)) { throw 'the parent is gone' }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $call = [ordered]@{ method = $Method; args = $Arguments; ms = $null; out = $null; error = $null }
    try { $call.out = & $script:Bios $Method $Arguments }
    catch { $call.error = "$_" }
    $call.ms = [math]::Round($clock.Elapsed.TotalMilliseconds, 1)
    $script:Data.calls += $call
    Save-Reader
    if ($call.error) { throw "$Method failed: $($call.error)" }
    $call.out
}

function Read-Register([int]$Address) {
    if ($AllowedRegisters -notcontains $Address) { throw "register $Address is not in the list" }
    # The lock that well-behaved monitoring programs share. Best effort: the BIOS does not take it.
    $held = $false
    if ($script:IsaLock) {
        try { $held = $script:IsaLock.WaitOne(500) } catch [Threading.AbandonedMutexException] { $held = $true }
    }
    try {
        $out = Invoke-Bios 'asio_hw_fun21' @{ Bank = [byte]($Address -shr 8); Index = [byte]($Address -band 0xFF) }
    }
    finally { if ($held) { $script:IsaLock.ReleaseMutex() } }
    # A missing answer must never pass for zero.
    if ($null -eq $out.Data -or $out.Data -gt 255) { throw ('register 0x{0:X3} answered 0x{1:X}' -f $Address, $out.Data) }
    [int]$out.Data
}

function ConvertTo-Rpm([int]$High, [int]$Low) {
    $count = ($High -shl 5) -bor ($Low -band 0x1F)
    if ($count -ge 0x1FFF) { return 0 }
    if ($count -lt 135) { return $null }
    [int][math]::Floor(1350000 / $count)
}

function Invoke-ReadPlan {
    $id = @($IdRegisters | ForEach-Object { Read-Register $_ })
    $vendor = ($id[0] -shl 8) -bor $id[1]
    $script:Data.chip = [ordered]@{ vendor = ('0x{0:X4}' -f $vendor); id = ('0x{0:X2}' -f $id[2]) }
    if ($vendor -ne 0x5CA3) { $script:Data.status = 'stopped: unknown chip'; return }

    foreach ($pass in 1..$Passes) {
        foreach ($c in $Channels) {
            $high = Read-Register $c.tach
            $low = Read-Register ($c.tach + 1)
            $duty = Read-Register $c.duty
            $mode = Read-Register $c.mode
            $script:Data.readings += [ordered]@{
                pass = $pass; header = $c.name; channel = $c.channel
                raw = [ordered]@{ tachHigh = $high; tachLow = $low; duty = $duty; mode = $mode }
                rpm = ConvertTo-Rpm $high $low
                dutyPercent = [int][math]::Floor(($duty * 100 + 127) / 255)
                chipMode = $mode -shr 4
            }
        }
    }

    foreach ($type in $FanTypes) {
        $p = Invoke-Bios 'GetFanPolicy' @{ FanType = [byte]$type }
        $script:Data.policies += [ordered]@{ fanType = $type; errorCode = $p.ErrorCode; mode = "$($p.Mode)"; profile = "$($p.Profile)"; source = "$($p.Source)"; lowLimit = $p.LowLimit }
        # A first answer that is an error means the parameters are not what we think.
        if ($type -eq 0 -and $p.ErrorCode -ne 0) { $script:Data.status = 'stopped: GetFanPolicy refused FanType 0'; return }
    }

    foreach ($p in @($script:Data.policies)) {
        if ($p.errorCode -eq 0 -and $p.profile.Trim() -eq 'Manual' -and @('PWM', 'DC', 'AUTO') -ccontains $p.mode.Trim()) {
            $c = Invoke-Bios 'GetManualFanCurve' @{ FanType = [byte]$p.fanType; Mode = $p.mode.Trim() }
            $script:Data.curves += [ordered]@{ fanType = $p.fanType; errorCode = $c.ErrorCode
                points = @(@($c.LowTemp, $c.LowDuty), @($c.MidTemp, $c.MidDuty), @($c.HighTemp, $c.HighDuty)) }
        }
    }
    $script:Data.status = 'complete'
}

function Invoke-ReaderRole {
    $script:Data = [ordered]@{ status = 'started'; chip = $null; readings = @(); policies = @(); curves = @(); calls = @(); error = $null }
    Save-Reader
    try {
        if ($Fake) {
            # Self-test only: no WMI.
            if ($Fake -eq 'hang') { $script:Bios = { Start-Sleep 60 } }
            else { $script:Bios = { @{ Data = 0 } } }
            $script:IsaLock = $null
        }
        else {
            $instance = Get-CimInstance -Namespace root/wmi -ClassName ASUSManagement -OperationTimeoutSec 10 | Select-Object -First 1
            if (-not $instance) { throw 'no ASUSManagement instance' }
            $script:Instance = $instance
            $script:Bios = $script:CimBios
            $script:IsaLock = [Threading.Mutex]::new($false, 'Global\Access_ISABUS.HTP.Method')
        }
        Invoke-ReadPlan
    }
    catch { $script:Data.status = 'failed'; $script:Data.error = "$_" }
    Save-Reader
}

# ---- Dry run ----
function Show-Plan {
    'Dry run: nothing below is executed. No elevation, no WMI, no service change.'
    "Would pause $Service if running (stop limit ${StopLimit}s, read limit ${ReadLimit}s, watchdog ${WatchdogLimit}s), then start it."
    'Get-CimInstance -Namespace root/wmi -ClassName ASUSManagement   (list the instance)'
    $n = 0
    $line = { param($a) 'asio_hw_fun21 Bank=0x{0:X2} Index=0x{1:X2}' -f ($a -shr 8), ($a -band 0xFF) }
    'Chip identity (stop here unless vendor is 0x5CA3):'
    foreach ($a in $IdRegisters) { $n++; '  ' + (& $line $a) }
    "Registers, $Passes passes, each pass:"
    foreach ($c in $Channels) {
        foreach ($a in $c.tach, ($c.tach + 1), $c.duty, $c.mode) { '  {0}   # {1}' -f (& $line $a), $c.name }
    }
    $n += $Passes * 4 * $Channels.Count
    'BIOS policy (stop if FanType 0 returns an error):'
    foreach ($t in $FanTypes) { $n++; "  GetFanPolicy FanType=$t" }
    'Only for a FanType whose answer is Profile=Manual:'
    '  GetManualFanCurve FanType=<that one> Mode=<the Mode it returned>'
    "$n calls, plus at most $($FanTypes.Count) GetManualFanCurve calls."
}

# ---- Self-test ----
function Invoke-SelfTest {
    $script:failures = 0
    function Check([string]$What, [bool]$Ok) {
        if ($Ok) { "ok   $What" } else { $script:failures++; "FAIL $What" }
    }
    $script:fake = 'Running'
    $script:starts = 0
    $script:SvcStatus = { $script:fake }
    $script:SvcStop = { $script:fake = 'Stopped' }
    $script:SvcStart = { $script:starts++; $script:fake = 'Running' }
    $folder = Join-Path ([IO.Path]::GetTempPath()) "fan selftest $PID"
    New-Item -ItemType Directory -Force $folder | Out-Null
    try {
        $r = Invoke-PausedRead { throw 'boom' } {}
        Check 'a failing read still restarts the service' ($script:fake -eq 'Running' -and $r.error -match 'boom' -and $script:starts -eq 1)

        $clock = [Diagnostics.Stopwatch]::StartNew()
        $r = Invoke-PausedRead { Invoke-Reader $folder 4 'hang' { $null } } {}
        Check 'a hung BIOS call is killed and the service restarted' ($r.read.outcome -like 'killed*' -and $script:fake -eq 'Running' -and $clock.Elapsed.TotalSeconds -lt 20)

        $r = Invoke-PausedRead { Invoke-Reader $folder 20 'hang' { 90 } } {}
        Check 'a hot CPU ends the read at once' ($r.read.outcome -like '*CPU at 90*' -and $script:fake -eq 'Running')

        $r = Invoke-PausedRead { Invoke-Reader $folder 20 'zero' { $null } } {}
        $data = Get-Content -Raw -LiteralPath (Join-Path $folder 'reader.json') | ConvertFrom-Json
        Check 'an unknown chip stops after the three identity reads' ($data.status -eq 'stopped: unknown chip' -and @($data.calls).Count -eq 3)

        $script:fake = 'Stopped'; $script:starts = 0
        $r = Invoke-PausedRead { 'read' } { throw 'no watchdog expected' }
        Check 'a service that was stopped stays stopped' ($script:fake -eq 'Stopped' -and $script:starts -eq 0 -and $r.read -eq 'read')

        $gone = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList '-NoProfile -Command exit' -WindowStyle Hidden -PassThru
        $gone.WaitForExit()
        $script:fake = 'Stopped'; $script:starts = 0
        Invoke-Watchdog $gone.Id 10
        Check 'the watchdog restarts the service when the parent is gone' ($script:fake -eq 'Running' -and $script:starts -eq 1)

        $script:Data = @{ calls = @() }
        $OutDir = $folder
        $script:Bios = { throw 'must not be reached' }
        $refused = 0
        foreach ($m in 'SetFanPolicy', 'SetManualFanCurve', 'asio_hw_fun22', 'getfanpolicy') {
            try { Invoke-Bios $m @{} } catch { if ("$_" -match 'not a read method') { $refused++ } }
        }
        try { Read-Register 0x109 } catch { if ("$_" -match 'not in the list') { $refused++ } }
        Check 'write methods and unlisted registers are refused' ($refused -eq 5 -and $script:Data.calls.Count -eq 0)

        $script:Bios = $script:CimBios
        function Invoke-CimMethod { [pscustomobject]@{ Data = 92; ReturnValue = $null; PSComputerName = 'x' } }
        $ok = (Read-Register 0x804F) -eq 92 -and -not $script:Data.calls[-1].out.Contains('PSComputerName')
        function Invoke-CimMethod { Write-Error 'WMI says no' }
        try { Read-Register 0x804F; $ok = $false } catch { $ok = $ok -and "$_" -match 'WMI says no' }
        function Invoke-CimMethod { [pscustomobject]@{ ReturnValue = $null } }
        try { Read-Register 0x804F; $ok = $false } catch {}
        Check 'a failed or empty WMI answer is an error, not a zero' $ok

        Check 'RPM conversion' ((ConvertTo-Rpm 42 6) -eq 1000 -and (ConvertTo-Rpm 0xFF 0x1F) -eq 0 -and $null -eq (ConvertTo-Rpm 0 1))
    }
    finally { Remove-Item -Recurse -Force -LiteralPath $folder }
    if ($script:failures) { exit 1 }
}

# ---- Entry ----
if ($Role -eq 'Watchdog') { Invoke-Watchdog $ParentPid $WatchdogLimit; exit 0 }
if ($Role -eq 'Reader') { Invoke-ReaderRole; exit 0 }
if ($DryRun) { Show-Plan; exit 0 }
if ($SelfTest) { Invoke-SelfTest; exit 0 }

if (-not $OutDir) { Write-Error 'Give -OutDir <folder> for the result, or -DryRun / -SelfTest.' }
$OutDir = (New-Item -ItemType Directory -Force -Path $OutDir).FullName

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    $arguments = ConvertTo-Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath, '-OutDir', $OutDir, '-Pause')
    try { $elevated = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList $arguments -Verb RunAs -PassThru }
    catch { 'Administrator rights were not granted; nothing was done.'; exit 2 }
    $elevated.WaitForExit()
    "Finished. Results are in $OutDir"
    exit $elevated.ExitCode
}

$code = 0
try {
    $bios = Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\BIOS'
    $report = [ordered]@{
        started = (Get-Date).ToString('o')
        board = "$($bios.BaseBoardProduct)".Trim()
        bios = "$($bios.BIOSVersion)".Trim()
        processes = @(Get-Process | Where-Object { $Watched.Contains($_.ProcessName) } | ForEach-Object { [ordered]@{ name = $_.ProcessName; note = $Watched[$_.ProcessName] } })
        drivers = @(Get-CimInstance Win32_SystemDriver | Where-Object { $_.State -eq 'Running' -and $Watched.Contains($_.Name) } | ForEach-Object { [ordered]@{ name = $_.Name; note = $Watched[$_.Name] } })
        blockers = @(Get-Process | Where-Object { $n = $_.ProcessName; $Blockers | Where-Object { $n -like $_ } } | ForEach-Object ProcessName | Sort-Object -Unique)
        cpuCelsiusBefore = Get-CpuTemp
        run = $null
    }
    Remove-Item -LiteralPath (Join-Path $OutDir 'reader.json') -ErrorAction SilentlyContinue
    Write-Host "Board $($report.board), BIOS $($report.bios)."
    foreach ($item in @($report.processes) + @($report.drivers)) { Write-Host "  running: $($item.name): $($item.note)" }

    if ($report.board -ne $Board) { $report.run = 'not run: another board'; $code = 3 }
    elseif ($report.blockers) { $report.run = 'not run: close these first'; $code = 3; Write-Warning "Close these and run again: $($report.blockers -join ', ')" }
    elseif ($null -ne $report.cpuCelsiusBefore -and $report.cpuCelsiusBefore -ge $HotCelsius - 10) { $report.run = 'not run: CPU too warm'; $code = 3; Write-Warning 'The CPU is warm. Wait for it to cool and run again.' }
    else {
        Write-Host "Pausing $Service and reading (under a minute). Do not restart or sleep the PC."
        $report.run = Invoke-PausedRead { Invoke-Reader $OutDir $ReadLimit '' { Get-CpuTemp } } { Start-Watchdog }
        if ($report.run.error) { $code = 1 }
    }
    $readerFile = Join-Path $OutDir 'reader.json'
    if (Test-Path -LiteralPath $readerFile) {
        $report.reader = Get-Content -Raw -LiteralPath $readerFile | ConvertFrom-Json
        if ($report.reader.status -ne 'complete') { $code = 1 }
        Remove-Item -LiteralPath $readerFile
    }
    $file = Join-Path $OutDir ('fan-first-read-{0:yyyyMMdd-HHmmss}.json' -f (Get-Date))
    $report | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $file -Encoding UTF8
    Write-Host "Service: $(& $script:SvcStatus). Read: $($report.reader.status). Saved $file"
}
catch { Write-Warning "$_"; $code = 1 }
if ($Pause) { Read-Host 'Press Enter to close' | Out-Null }
exit $code
