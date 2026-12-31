<#
.SYNOPSIS
InterMux as somebody without administrator rights uses it, from the first installation to the
uninstall, and once more as an update from 3.0.0-beta.2.1. Made for CI, for Windows PowerShell 5.1:
it makes a user account for the test and removes it again. Run it as administrator on a machine you
can throw away, with no InterMux installed. It leaves none.

Who does what: the administrator runs setup and the uninstall, with the same arguments as the window's
own "Set up", because nobody can answer Windows' question for a password here. Everything else runs as
the new user: the window, its bridge, the routed program, and what needs administrator rights.
A test network (windows/engine/e2e/fakenet) answers every request with its name, so a reply shows
which network a program used.

The last line is "NORMAL USER: ok", or "NORMAL USER: failed" with exit code 1. A check that could not
be made has failed.
#>
param(
    [string]$Exe = "$PSScriptRoot\..\dist\InterMux.exe",
    [string]$Fakenet = "$PSScriptRoot\..\dist\testnet\fakenet.exe",   # with wintun.dll next to it
    [string]$Pictures = "$PSScriptRoot\..\dist\pictures"              # where pictures of the window go
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$user = "intermux-test"
$work = Join-Path $env:ProgramData "intermux-normal-user"   # users may read what is made here
$network = "E2E VPN B"
$oldUrl = "https://github.com/Rishi-Bhati/intermux/releases/download/linux-v3.0.0-beta.2.1/InterMux.exe"
$oldHash = "e62c4abf1ba9c6f049c398cec208747757342d1d60406692fd5d581ccefb751c"

# Both sides talk to the engine with this.
$common = @'
$ErrorActionPreference = "Stop"
$script:failed = 0
function Check([string]$Name, [bool]$Ok, [string]$Detail = "") {
    if ($Ok) { Write-Output "PASS  $Name" } else { Write-Output "FAIL  $Name  [$Detail]"; $script:failed++ }
}
function Ask([string]$Action, [hashtable]$Params = @{}) {
    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream(".", "ProtectedPrefix\Administrators\InterMux\engine",
        [System.IO.Pipes.PipeAccessRights]0x0012018B, [System.IO.Pipes.PipeOptions]::None,
        [System.Security.Principal.TokenImpersonationLevel]::Identification, [System.IO.HandleInheritability]::None)
    try {
        $pipe.Connect(10000)
        $script:owner = $pipe.GetAccessControl().GetOwner([System.Security.Principal.SecurityIdentifier]).Value
        $bytes = [System.Text.Encoding]::UTF8.GetBytes((@{ v = 1; action = $Action; params = $Params } | ConvertTo-Json -Compress -Depth 8) + "`n")
        $pipe.Write($bytes, 0, $bytes.Length)
        $pipe.Flush()
        (New-Object System.IO.StreamReader($pipe, [System.Text.Encoding]::UTF8)).ReadLine() | ConvertFrom-Json
    } finally { $pipe.Dispose() }
}
function Pins { (Ask "status").data.pins | Where-Object { $_ } }
function Wait-Until([scriptblock]$Condition, [int]$Seconds = 20) {
    $end = (Get-Date).AddSeconds($Seconds)
    do { if (& $Condition) { return $true }; Start-Sleep -Milliseconds 500 } while ((Get-Date) -lt $end)
    return $false
}
'@

# What the normal user runs, one part at a time.
$child = 'param([string]$Part, [string]$Work, [string]$Adapter, [string]$AdminSid, [string]$AdminPin)' + "`n" + $common + @'

$exe = "$env:ProgramFiles\InterMux\InterMux.exe"
$app = "$Work\routed.exe"      # copies of curl: InterMux tells programs apart by their path
$other = "$Work\other.exe"
$said = "$Work\out\routed.txt"  # what the routed program was answered
$url = "http://1.1.1.1/"

function Refused([string]$Name, $Reply) {
    Check $Name (-not $Reply.ok -and $Reply.error.code -eq "permission_denied") ($Reply | ConvertTo-Json -Compress -Depth 8)
}
function Fails([string]$Name, [scriptblock]$Do) {
    $said = ""
    try { $said = & $Do 2>&1 | Out-String; $ok = $false } catch { $e = $_.Exception; while ($e.InnerException) { $e = $e.InnerException }; $said = "$($e.GetType().Name): $($e.Message)"; $ok = $e -is [System.UnauthorizedAccessException] }
    Check $Name $ok $said
}

Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Test -Name Win -MemberDefinition @"
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, [Out] int[] rect);
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
"@

# A picture of the window alone, not of the desktop around it. Not a check: a machine without a screen
# may not give one.
function Save-Picture($Window, [string]$Name) {
    try {
        Start-Sleep -Seconds 3   # the window draws what it was told
        $r = New-Object int[] 4
        if (-not [Test.Win]::GetWindowRect($Window.MainWindowHandle, $r)) { throw "the window has no place on the screen" }
        $picture = New-Object System.Drawing.Bitmap(($r[2] - $r[0]), ($r[3] - $r[1]))
        $canvas = [System.Drawing.Graphics]::FromImage($picture)
        $dc = $canvas.GetHdc()
        $ok = [Test.Win]::PrintWindow($Window.MainWindowHandle, $dc, 2)   # 2: also what the graphics card draws
        $canvas.ReleaseHdc($dc)
        $colours = @{}
        for ($x = 0; $x -lt $picture.Width; $x += 16) { for ($y = 0; $y -lt $picture.Height; $y += 16) { $colours[$picture.GetPixel($x, $y).ToArgb()] = 1 } }
        $picture.Save("$Work\out\$Part-$Name.png", [System.Drawing.Imaging.ImageFormat]::Png)
        Write-Output "INFO  picture $Part-$Name.png, $($picture.Width)x$($picture.Height), $($colours.Count) colours, taken: $ok"
        $canvas.Dispose(); $picture.Dispose()
    } catch { Write-Output "INFO  no picture '$Name': $_" }
}

# The window, as from the Start menu. Fills $script:window.
function Open-Window([string]$When) {
    $script:window = Start-Process -FilePath $exe -PassThru
    $null = $script:window.Handle   # keeps the exit code readable
    $null = Wait-Until { $script:window.Refresh(); $script:window.HasExited -or $script:window.MainWindowHandle -ne [IntPtr]::Zero } 60
    if ($script:window.HasExited) { Check "the window opens $When" $false "InterMux.exe ended with $($script:window.ExitCode)"; $script:window = $null; return }
    Check "the window opens $When" ($script:window.MainWindowHandle -ne [IntPtr]::Zero) "no window after a minute"
    $id = $script:window.Id
    Check "the window starts its helper $When" (Wait-Until { @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$id" | Where-Object { $_.CommandLine -like '*--bridge*' }).Count -eq 1 }) "no --bridge process"
    Start-Sleep -Seconds 5
    $script:window.Refresh()
    Check "the window stays open and answers $When" (-not $script:window.HasExited -and $script:window.Responding) "it ended or hangs"
}
function Close-Window([string]$When) {
    if (-not $script:window) { return }
    $id = $script:window.Id
    $asked = $script:window.CloseMainWindow()
    $gone = $script:window.WaitForExit(20000)
    Check "the window closes $When" ($asked -and $gone -and $script:window.ExitCode -eq 0) "asked: $asked, gone: $gone, exit code: $(if ($gone) { $script:window.ExitCode })"
    if (-not $gone) { $script:window.Kill() }
    Check "its helper ends with it $When" (Wait-Until { @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$id").Count -eq 0 }) "it still runs"
    $script:window = $null
}

# The window's own helper, asked the way the window asks it.
function Open-Bridge {
    $info = New-Object System.Diagnostics.ProcessStartInfo($exe, "--bridge")
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $script:bridge = [System.Diagnostics.Process]::Start($info)
    $script:asked = 0
    $script:reading = $null
}
function Close-Bridge {
    if (-not $script:bridge) { return }
    $script:bridge.StandardInput.Close()
    if (-not $script:bridge.WaitForExit(15000)) { $script:bridge.Kill() }
    $script:bridge = $null
}
function Tell([string]$Op, [hashtable]$Arguments = @{}) {
    $script:asked++
    $bytes = [System.Text.Encoding]::UTF8.GetBytes((@{ v = 1; id = $script:asked; op = $Op; args = $Arguments } | ConvertTo-Json -Compress -Depth 8) + "`n")
    $script:bridge.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
    $script:bridge.StandardInput.BaseStream.Flush()
    $end = (Get-Date).AddSeconds(60)
    while ($true) {
        if (-not $script:reading) { $script:reading = $script:bridge.StandardOutput.ReadLineAsync() }
        $left = [int]($end - (Get-Date)).TotalMilliseconds
        if ($left -le 0 -or -not $script:reading.Wait($left)) { throw "no answer to $Op within a minute" }
        $line = $script:reading.Result
        $script:reading = $null
        if ($null -eq $line) { throw "the helper ended without an answer to $Op" }
        $reply = $line | ConvertFrom-Json
        if ($reply.id -ne $script:asked) { continue }
        if ($reply.error) { throw "$Op failed: $($reply.error.code): $($reply.error.message)" }
        return $reply.result
    }
}
function Get-Row { @((Tell "snapshot" @{ force = $true }).bindings | Where-Object { $_ -and $_.app -eq $app -and $_.iface -eq $Adapter }) }
function Check-Connected {
    $script:seen = $null
    $ok = Wait-Until { $script:seen = Tell "snapshot" @{ force = $true }; $script:seen.daemon_connected -and @($script:seen.interfaces | Where-Object { $_.name -eq $Adapter -and $_.bindable }).Count -eq 1 } 30
    Check "InterMux is connected and lists the network" $ok "connected: $($script:seen.daemon_connected), networks: $(@($script:seen.interfaces | ForEach-Object { $_.name }) -join ', ')"
    Check "nothing asks for setup" (-not $script:seen.engine.needs_setup) ($script:seen.engine | ConvertTo-Json -Compress)
}

# The answer a program gets that the user starts without InterMux, or "".
function Get-Via([string]$Program) {
    $ErrorActionPreference = "Continue"
    $out = & $Program -s -4 --connect-timeout 4 --max-time 8 $url 2>$null
    if ($LASTEXITCODE -ne 0) { return "" }
    return ($out | Out-String).Trim()
}
function Get-Said { if (Test-Path $said) { try { @(Get-Content $said -ErrorAction Stop | Where-Object { $_ } | Select-Object -Unique) } catch { @() } } else { @() } }
function Clear-Said { if (Test-Path $said) { Remove-Item $said -Force } }

# A Start menu entry of the user's own. InterMux starts a program with the arguments of its entry.
function New-Entry {
    $folder = [Environment]::GetFolderPath("Programs", "Create")
    New-Item -ItemType Directory -Force $folder | Out-Null
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut("$folder\Routed program.lnk")
    $link.TargetPath = $app
    $link.Arguments = "-s -N -4 --max-time 40 -o `"$said`" ${url}stream"
    $link.WorkingDirectory = $Work
    $link.Save()
}
function Check-Routed([string]$When) {
    $ok = Wait-Until { (Get-Said) -contains "network-b" } 20
    Check "the program that InterMux started uses the chosen network $When" ($ok -and @(Get-Said).Count -eq 1) "it was answered: $(@(Get-Said) -join ', ')"
}
function Check-Others {
    $o = Get-Via $other
    Check "another program keeps the default network" ($o -ne "" -and $o -notlike "network-*") $o
}

$script:window = $null
$script:bridge = $null
try {
    $me = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    $isAdmin = (New-Object System.Security.Principal.WindowsPrincipal($me)).IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)
    Check "this is a normal user" (-not $isAdmin -and $me.User.Value -ne $AdminSid) $me.Name

    switch ($Part) {
        "new" {
            Open-Window "the first time"
            Open-Bridge
            Check-Connected
            Check "there is no route yet" (@($script:seen.bindings | Where-Object { $_ }).Count -eq 0) ($script:seen.bindings | ConvertTo-Json -Compress)
            if ($script:window) { Save-Picture $script:window "open" }
            New-Entry
            Clear-Said
            $made = @(Tell "batch" @{ ops = @(@{ op = "bind"; iface = $Adapter; app = $app; running_policy = "close" }) })[0]
            Check "one program can be routed" ([bool]$made.ok) ($made | ConvertTo-Json -Compress -Depth 8)
            Check-Routed "the first time"
            $row = @(Get-Row)
            Check "the route is shown as routed" ($row.Count -eq 1 -and $row[0].saved -and $row[0].status -eq "routed") ($row | ConvertTo-Json -Compress)
            Check-Others
            if ($script:window) { Save-Picture $script:window "routed" }
            $null = Tell "kill_app" @{ app = $app }
            Close-Bridge
            Close-Window "the first time"

            Open-Window "again"
            Open-Bridge
            Check-Connected
            $row = @(Get-Row)
            Check "the route is still there after closing and opening" ($row.Count -eq 1 -and $row[0].saved) ($row | ConvertTo-Json -Compress)
            if ($script:window) { Save-Picture $script:window "again" }
            Clear-Said
            $null = Tell "start_app" @{ iface = $Adapter; app = $app }
            Check-Routed "after opening again"
            $null = Tell "kill_app" @{ app = $app }
            $null = Tell "remove_route" @{ iface = $Adapter; app = $app }
            Check "a removed route is gone" (@(Get-Row).Count -eq 0) "it is still listed"
            Close-Bridge
            Close-Window "again"
        }
        "rights" {
            $reply = Ask "ping"
            Check "the engine answers" ($reply.ok -and $reply.data.pong) ($reply | ConvertTo-Json -Compress)
            Check "the pipe belongs to administrators" ($script:owner -in "S-1-5-18", "S-1-5-32-544") $script:owner

            Check "the administrator's route is not shown" (@(Pins).Count -eq 0) (@(Pins) | ConvertTo-Json -Compress)
            $app = "$env:SystemRoot\System32\where.exe"
            $reply = Ask "pin_exe" @{ app = $app; iface = $Adapter }
            Check "a route of one's own can be made" ([bool]$reply.ok) ($reply | ConvertTo-Json -Compress -Depth 8)
            $pins = @(Pins)
            Check "one's own route is shown, and no other" ($pins.Count -eq 1 -and $pins[0].app -eq $app) ($pins | ConvertTo-Json -Compress)
            $seen = (Ask "counters").data.bindings.PSObject.Properties.Name
            Check "the administrator's traffic is not shown" ($seen -notcontains $AdminPin) "$seen"

            Refused "the administrator's route cannot be removed" (Ask "remove_route" @{ id = $AdminPin })
            Refused "the administrator's route cannot be moved" (Ask "move_route" @{ id = $AdminPin; iface = $Adapter })
            Refused "the setting for all users cannot be changed" (Ask "set_settings" @{ reconnect_on_move = $false })
            Refused "the engine cannot be ended" (Ask "shutdown")
            $log = Ask "log_tail" @{ log = "engine" }
            Check "the log comes without the administrator" ($log.ok -and $log.data.text -and $log.data.text -notlike "*$AdminSid*") "$($log.error.message)"

            $folder = Join-Path $env:ProgramData "InterMux"
            Fails "the engine's folder cannot be listed" { [System.IO.Directory]::GetFileSystemEntries($folder) }
            Fails "the engine's log cannot be read" { [System.IO.File]::ReadAllText("$folder\logs\engine.log") }
            Fails "nothing can be put into the engine's folder" { [System.IO.File]::WriteAllText("$folder\new.txt", "x") }
            Fails "the engine's program cannot be changed" { [System.IO.File]::OpenWrite("$env:ProgramFiles\InterMux\intermux-net.exe").Dispose() }
            Fails "nobody else can make a pipe with the protected name" {
                (New-Object System.IO.Pipes.NamedPipeServerStream("ProtectedPrefix\Administrators\InterMux\test")).Dispose()
            }
            sc.exe stop InterMuxEngine | Out-Null
            Check "the service cannot be stopped" ($LASTEXITCODE -eq 5) "sc.exe exited with $LASTEXITCODE"
            Check "a reset works" ([bool](Ask "reset").ok)
            Check "one's own route is gone after it" (@(Pins).Count -eq 0)
        }
        "old" {
            # With 3.0.0-beta.2.1. What it saved for the user before does not count.
            Remove-Item "$env:LOCALAPPDATA\InterMux" -Recurse -Force -ErrorAction SilentlyContinue
            Open-Bridge
            $script:seen = $null
            $ok = Wait-Until { $script:seen = Tell "snapshot" @{ force = $true }; $script:seen.daemon_connected -and @($script:seen.interfaces | Where-Object { $_.name -eq $Adapter }).Count -eq 1 } 30
            Check "3.0.0-beta.2.1 is connected and lists the network" $ok ($script:seen.engine | ConvertTo-Json -Compress)
            New-Entry
            Clear-Said
            $null = Tell "set_settings" @{ route_on_start = $true }   # "Route on every start"
            $made = @(Tell "batch" @{ ops = @(@{ op = "bind"; iface = $Adapter; app = $app; running_policy = "close" }) })[0]
            Check "3.0.0-beta.2.1 makes the route" ([bool]$made.ok) ($made | ConvertTo-Json -Compress -Depth 8)
            # Only information: this test is about the version that is built here.
            $null = Wait-Until { @(Get-Said).Count -gt 0 } 20
            Write-Output "INFO  with 3.0.0-beta.2.1 the program was answered: $(@(Get-Said) -join ', ')"
            $null = Tell "kill_app" @{ app = $app }
            $row = @(Get-Row)
            $oldOutside = Wait-Until { $null = Tell "snapshot" @{ force = $true }; (Get-Via $app) -eq "network-b" } 20
            [System.IO.File]::WriteAllText("$Work\out\old-outside.txt", $(if ($oldOutside) { "1" } else { "0" }), (New-Object System.Text.UTF8Encoding $false))
            $answered = Get-Via $app
            if ($answered -ne "network-b") {
                $pinsNow = @(Pins | ForEach-Object { $_ | Select-Object -ExcludeProperty id,owner_sid })
                Write-Output "INFO  engine pins (without ids): $($pinsNow | ConvertTo-Json -Compress -Depth 8)"
                $bridgeLog = "$env:LOCALAPPDATA\InterMux\logs\bridge.log"
                if (Test-Path $bridgeLog) {
                    Get-Content $bridgeLog -Tail 30 | ForEach-Object { Write-Output "INFO  bridge log: $(($_ -replace [regex]::Escape($env:USERNAME), '***'))" }
                } else {
                    Write-Output "INFO  bridge log: none at $bridgeLog"
                }
            }
            Write-Output "INFO  with 3.0.0-beta.2.1 a program started without InterMux was answered: $answered"
            Check "3.0.0-beta.2.1 has saved the route" ($row.Count -eq 1 -and $row[0].saved) ($row | ConvertTo-Json -Compress)
            Close-Bridge
        }
        "updated" {
            $oldOutside = $false
            if (Test-Path "$Work\out\old-outside.txt") { $oldOutside = ((Get-Content "$Work\out\old-outside.txt" -Raw) -match "^1") }
            $worksNow = Wait-Until { (Get-Via $app) -eq "network-b" } 20
            $detailNow = Get-Via $app
            if (-not $oldOutside) { $detailNow = "the old version had not got the route working; now: $detailNow" }
            Check "the route works after the update, before the window was open" $worksNow $detailNow
            Open-Window "after the update"
            Open-Bridge
            Check-Connected
            $row = @(Get-Row)
            Check "the route is still there after the update" ($row.Count -eq 1 -and $row[0].saved) ($row | ConvertTo-Json -Compress)
            Check "so is the setting" ([bool]$script:seen.settings.route_on_start) ($script:seen.settings | ConvertTo-Json -Compress)
            if ($script:window) { Save-Picture $script:window "open" }
            Close-Bridge
            Close-Window "after the update"
            Open-Window "again after the update"
            Open-Bridge
            Check "the route is there after opening again" (@(Get-Row).Count -eq 1) "it is not listed"
            Clear-Said
            $null = Tell "start_app" @{ iface = $Adapter; app = $app }
            Check-Routed "after the update"
            $null = Tell "kill_app" @{ app = $app }
            Check "the route holds for a program started without InterMux" (Wait-Until { (Get-Via $app) -eq "network-b" } 20) (Get-Via $app)
            Check-Others
            $null = Tell "remove_route" @{ iface = $Adapter; app = $app }
            $ok = Wait-Until { $o = Get-Via $app; $o -ne "" -and $o -notlike "network-*" } 20
            Check "without its route the program is back on the default network" $ok (Get-Via $app)
            Close-Bridge
            Close-Window "at the end"
        }
        default { throw "no part '$Part'" }
    }
} catch {
    Write-Output "FAIL  the part '$Part' stopped early: $_ $($_.ScriptStackTrace)"
    $script:failed++
} finally {
    # Nothing of this user may still run when the administrator goes on.
    try { Close-Bridge } catch { Write-Output "INFO  $_" }
    if ($script:window -and -not $script:window.HasExited) { $script:window.Kill() }
    Get-Process routed, other -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}
Write-Output "DONE $script:failed"
'@

function New-Password {
    $bytes = New-Object byte[] 24
    $random = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    $random.GetBytes($bytes)
    $random.Dispose()
    $password = New-Object System.Security.SecureString
    # The last four are there for the rules about what a password must have.
    foreach ($c in ([Convert]::ToBase64String($bytes) + "aA1!").ToCharArray()) { $password.AppendChar($c) }
    $password.MakeReadOnly()
    return $password
}

# Runs one part as the normal user and prints what it says, line by line.
function Invoke-Part([string]$Part, [string]$AdminPin = "none") {
    Write-Host "== as the normal user: $Part"
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
    $info.Arguments = "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$work\child.ps1`" $Part `"$work`" `"$network`" $adminSid $AdminPin"
    $info.UserName = $user
    $info.Domain = $env:COMPUTERNAME
    $info.Password = $password
    $info.LoadUserProfile = $true
    $info.WorkingDirectory = $env:SystemRoot   # the current folder may be closed to the new user
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($info)
    $err = $process.StandardError.ReadToEndAsync()
    # Up to its last line, not to the end of the stream: a program it left running holds that open.
    $end = (Get-Date).AddMinutes(6)
    $done = $null
    while ($null -eq $done) {
        $read = $process.StandardOutput.ReadLineAsync()
        $left = [int]($end - (Get-Date)).TotalMilliseconds
        if ($left -le 0 -or -not $read.Wait($left)) { break }
        if ($null -eq $read.Result) { break }
        Write-Host $read.Result
        if ($read.Result -match '^DONE (\d+)\s*$') { $done = [int]$Matches[1] }
    }
    if (-not $process.WaitForExit(10000)) { taskkill.exe /T /F /PID $process.Id | Out-Null }
    if ($err.Wait(5000) -and $err.Result) { Write-Host $err.Result }
    if ($null -eq $done) { Add-Failure "the part '$Part' came to no end" }
    elseif ($done -gt 0) { Add-Failure "$done checks of the part '$Part'" }
}

$script:faults = @()
function Add-Failure([string]$What) { Write-Host "FAIL  $What"; $script:faults += $What }

# Runs InterMux as the administrator and waits for it. What it prints has the reason of a failed setup.
function Invoke-InterMux([string]$File, [string[]]$Arguments) {
    $p = Start-Process -FilePath $File -ArgumentList $Arguments -Wait -PassThru -RedirectStandardOutput "$work\admin.out" -RedirectStandardError "$work\admin.err"
    Get-Content "$work\admin.out", "$work\admin.err" -ErrorAction SilentlyContinue | Write-Host
    if ($p.ExitCode -ne 0) { throw "InterMux.exe $Arguments ended with $($p.ExitCode)" }
    Write-Host "PASS  as the administrator: InterMux.exe $Arguments"
}

function Uninstall-InterMux {
    Invoke-InterMux $Exe @("--uninstall", "--quiet")
    $left = @("$env:ProgramFiles\InterMux", "$env:ProgramData\InterMux", "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\InterMux.lnk" | Where-Object { Test-Path $_ })
    if (Get-Service InterMuxEngine -ErrorAction SilentlyContinue) { $left += "the service" }
    if ($left.Count) { throw "the uninstall left $($left -join ', ')" }
    Write-Host "PASS  the uninstall left nothing"
}

# One half of the test. A failure in it does not keep the other half from running.
function Invoke-Half([string]$Name, [scriptblock]$Do) {
    Write-Host "==== $Name"
    $before = $script:faults.Count
    try { & $Do } catch { Add-Failure "${Name}: $_ $($_.ScriptStackTrace)" }
    if ($script:faults.Count -gt $before) {
        & "$PSScriptRoot\show-engine-logs.ps1"
        # The next half starts from nothing.
        try { Invoke-InterMux $Exe @("--uninstall", "--quiet") } catch { Write-Host "the uninstall after it: $_" }
    }
}

$net = $null
$sid = $null
. ([scriptblock]::Create($common))
try {
    $Exe = (Resolve-Path $Exe).Path
    New-Item -ItemType Directory -Force $work, "$work\out", $Pictures | Out-Null
    if (Get-Service InterMuxEngine -ErrorAction SilentlyContinue) {
        # In CI another test may have stopped half way. Anywhere else it is somebody's own.
        if (-not $env:CI) { throw "InterMux is installed on this machine" }
        Write-Host "INFO  a step before left InterMux installed; it goes first"
        Invoke-InterMux $Exe @("--uninstall", "--quiet")
    }
    $Pictures = (Resolve-Path $Pictures).Path
    Copy-Item "$env:SystemRoot\System32\curl.exe" "$work\routed.exe" -Force
    Copy-Item "$env:SystemRoot\System32\curl.exe" "$work\other.exe" -Force
    Set-Content "$work\child.ps1" $child -Encoding UTF8
    $adminSid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value

    $password = New-Password
    Get-LocalUser $user -ErrorAction SilentlyContinue | Remove-LocalUser
    $sid = (New-LocalUser $user -Password $password -Description "Test of InterMux, removed at its end").SID.Value
    Add-LocalGroupMember -SID "S-1-5-32-545" -Member $user
    icacls.exe "$work\out" /grant "*${sid}:(OI)(CI)M" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "the new user got no folder to write to" }

    Write-Host "==== the test network"
    $net = Start-Process -FilePath (Resolve-Path $Fakenet).Path -PassThru -WindowStyle Hidden -ArgumentList "serve", "`"$network`"", "network-b", "10.77.1.2" `
        -RedirectStandardOutput "$work\net.out" -RedirectStandardError "$work\net.err"
    if (-not (Wait-Until { (Get-Content "$work\net.out" -ErrorAction SilentlyContinue) -contains "ready" } 30)) {
        throw "it did not start: $(Get-Content "$work\net.err" -ErrorAction SilentlyContinue)"
    }

    Invoke-Half "a new installation" {
        Invoke-InterMux $Exe @("--setup", "--for", $sid)
        Invoke-Part "new"
        # A route of the administrator, for the checks of the next part.
        $reply = Ask "pin_exe" @{ app = "$env:SystemRoot\System32\curl.exe"; iface = $network }
        if (-not $reply.ok) { throw "the administrator's own route failed: $($reply.error.message)" }
        $pin = $reply.data.pin.id
        Invoke-Part "rights" $pin
        if (@(Pins | Where-Object { $_.id -eq $pin }).Count -eq 1) { Write-Host "PASS  the administrator's route is still there" }
        else { Add-Failure "the administrator's route is gone" }
        Uninstall-InterMux
    }

    Invoke-Half "an update from 3.0.0-beta.2.1" {
        $old = "$work\InterMux-beta.2.1.exe"
        Invoke-WebRequest -UseBasicParsing $oldUrl -OutFile $old
        if ((Get-FileHash $old -Algorithm SHA256).Hash -ne $oldHash) { throw "the old version is not the published one" }
        Invoke-InterMux $old @("--setup")
        Invoke-Part "old"
        Invoke-InterMux $Exe @("--setup", "--for", $sid)
        Invoke-Part "updated"
        Uninstall-InterMux
    }
} catch {
    Add-Failure "$_ $($_.ScriptStackTrace)"
} finally {
    if ($net -and -not $net.HasExited) { Stop-Process -Id $net.Id -Force -ErrorAction SilentlyContinue }
    Copy-Item "$work\out\*.png" $Pictures -ErrorAction SilentlyContinue
    if ($sid) {
        # What the user left running, their account, and their folder.
        Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
            (Invoke-CimMethod -InputObject $_ -MethodName GetOwnerSid -ErrorAction SilentlyContinue).Sid -eq $sid
        } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
        Get-LocalUser $user -ErrorAction SilentlyContinue | Remove-LocalUser -ErrorAction Continue
        $gone = Wait-Until {
            Get-CimInstance Win32_UserProfile -Filter "SID='$sid'" -ErrorAction SilentlyContinue | Remove-CimInstance -ErrorAction SilentlyContinue
            $null -eq (Get-CimInstance Win32_UserProfile -Filter "SID='$sid'" -ErrorAction SilentlyContinue)
        } 20
        if (-not $gone) { Write-Host "INFO  the test user's folder stays" }
    }
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
if ($script:faults.Count) {
    Write-Host "NORMAL USER: failed"
    $script:faults | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host "NORMAL USER: ok"
exit 0
