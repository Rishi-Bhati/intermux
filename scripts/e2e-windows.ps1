<#
.SYNOPSIS
End-to-end routing test of the Windows engine on a real Windows machine (made for CI).

It installs the engine as a service and creates two simulated networks, "E2E VPN B" and "E2E VPN C",
that answer every request with their own name. A reply therefore shows which network an app used.
Run as administrator on a machine you can throw away: it changes routes and installs a service.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string]$Engine,    # intermux-net.exe
    [Parameter(Mandatory)] [string]$Wintun,    # wintun.dll
    [Parameter(Mandatory)] [string]$Fakenet    # fakenet.exe (windows/engine/e2e/fakenet)
)
$ErrorActionPreference = "Stop"

$installDir = Join-Path $env:ProgramFiles "InterMux"
$work = Join-Path ([IO.Path]::GetTempPath()) "intermux-e2e"
$log = Join-Path $env:ProgramData "InterMux\logs\engine.log"
$url = "http://1.1.1.1/"
$ntp = "162.159.200.123:123"   # a public time server: a real reply shows that UDP left through the default network
$B = "E2E VPN B"
$C = "E2E VPN C"
$script:failed = @()
$script:nets = @{}

function Send-Engine([string]$Action, [hashtable]$Params = @{}) {
    # FILE_GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES: the pipe refuses GENERIC_WRITE.
    $rights = [System.IO.Pipes.PipeAccessRights]0x0012018B
    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream(".", "ProtectedPrefix\Administrators\InterMux\engine", $rights,
        [System.IO.Pipes.PipeOptions]::None,
        [System.Security.Principal.TokenImpersonationLevel]::Identification,
        [System.IO.HandleInheritability]::None)
    try {
        $pipe.Connect(10000)
        $json = @{ v = 1; action = $Action; params = $Params } | ConvertTo-Json -Compress -Depth 8
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($json + "`n")
        $pipe.Write($bytes, 0, $bytes.Length)
        $pipe.Flush()
        $reply = (New-Object System.IO.StreamReader($pipe, [System.Text.Encoding]::UTF8)).ReadLine()
    } finally {
        $pipe.Dispose()
    }
    $r = $reply | ConvertFrom-Json
    if (-not $r.ok) { throw "$Action failed: $($r.error.code): $($r.error.message)" }
    return $r.data
}

function Check([string]$Name, [bool]$Ok, [string]$Detail = "") {
    if ($Ok) { Write-Host "PASS  $Name" }
    else {
        Write-Host "FAIL  $Name  [$Detail]"
        $script:failed += $Name
    }
}

# Body of an HTTP request made by one app, or "" when it got no answer.
function Get-Via([string]$Exe, [string]$Address = $url) {
    $out = & $Exe -s -4 --connect-timeout 4 --max-time 8 $Address 2>$null
    if ($LASTEXITCODE -ne 0) { return "" }
    return (($out | Out-String).Trim())
}

function Wait-Until([scriptblock]$Condition, [int]$Seconds = 12) {
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return $false
}

function Start-Net([string]$Name, [string]$Label, [string]$Address) {
    $out = Join-Path $work "$Label.out"
    if (Test-Path $out) { Remove-Item $out -Force }
    $script:nets[$Name] = Start-Process -FilePath (Join-Path $work "fakenet.exe") -PassThru -WindowStyle Hidden `
        -ArgumentList "serve", "`"$Name`"", $Label, $Address -RedirectStandardOutput $out -RedirectStandardError "$out.err"
    if (-not (Wait-Until { (Get-Content $out -ErrorAction SilentlyContinue) -contains "ready" } 20)) {
        throw "network $Name did not start: $(Get-Content "$out.err" -ErrorAction SilentlyContinue)"
    }
}

function Stop-Net([string]$Name) {
    Stop-Process -Id $script:nets[$Name].Id -Force
    $script:nets[$Name].WaitForExit()
}

# Reply to a datagram sent by one app: a network's label, "time" from the real server, or "".
function Get-UdpVia([string]$Exe) {
    $out = & $Exe udp $ntp 2>$null
    if ($LASTEXITCODE -ne 0) { return "" }
    return (($out | Out-String).Trim())
}

function Start-Stream([string]$Exe, [string]$Label) {
    $file = Join-Path $work "stream.txt"
    if (Test-Path $file) { Remove-Item $file -Force }
    $p = Start-Process -FilePath $Exe -PassThru -WindowStyle Hidden -ArgumentList "-s", "-N", "-4", "${url}stream" -RedirectStandardOutput $file
    $null = $p.Handle   # keeps the exit code readable
    Check "a long download runs on $Label" (Wait-Until { (Get-Content $file -ErrorAction SilentlyContinue) -contains $Label })
    return $p
}

function Restart-Engine {
    Restart-Service InterMuxEngine -Force
    Check "the engine answers after a restart" (Wait-Until { try { (Send-Engine "ping").pong } catch { $false } } 20)
}

function Get-Pin([string]$Id) { (Send-Engine "status").pins | Where-Object { $_.id -eq $Id } }

try {
    New-Item -ItemType Directory -Force -Path $work, $installDir | Out-Null
    Copy-Item $Engine (Join-Path $installDir "intermux-net.exe") -Force
    Copy-Item $Wintun (Join-Path $installDir "wintun.dll") -Force
    Copy-Item $Fakenet (Join-Path $work "fakenet.exe") -Force
    Copy-Item $Wintun (Join-Path $work "wintun.dll") -Force
    # Same program, different paths: InterMux routes by the program's path.
    $routed = Join-Path $work "routed.exe"
    $other = Join-Path $work "other.exe"
    $udp = Join-Path $work "udp.exe"
    $otherUdp = Join-Path $work "other-udp.exe"
    Copy-Item "$env:SystemRoot\System32\curl.exe" $routed -Force
    Copy-Item "$env:SystemRoot\System32\curl.exe" $other -Force
    Copy-Item $Fakenet $udp -Force
    Copy-Item $Fakenet $otherUdp -Force

    Write-Host "== networks"
    Start-Net $B "network-b" "10.77.1.2"
    Start-Net $C "network-c" "10.77.2.2"

    Write-Host "== engine service"
    New-Service -Name InterMuxEngine -BinaryPathName "`"$installDir\intermux-net.exe`" service run" -StartupType Manual | Out-Null
    Start-Service InterMuxEngine
    Check "the engine answers" (Wait-Until { try { (Send-Engine "ping").pong } catch { $false } } 20)

    $tail = Send-Engine "log_tail" @{ log = "engine" }
    Check "the engine sends the end of its own log" ($tail.text -like "*engine ready*") "$($tail.text)"

    $nics = (Send-Engine "interfaces" @{ include_all = $true }).interfaces
    $nics | Format-Table name, description, kind, up, bindable, default_route -AutoSize | Out-String -Width 200 | Write-Host
    $default = $nics | Where-Object { $_.default_route -and $_.name -notlike "E2E*" } | Select-Object -First 1
    Check "the machine's own network can be routed to" ($null -ne $default -and $default.bindable) "$($default.name)"
    Check "both simulated networks can be routed to" (@($nics | Where-Object { $_.name -like "E2E*" -and $_.bindable }).Count -eq 2)

    $direct = Get-Via $other
    Check "before any route the app uses the default network" ($direct -ne "" -and $direct -notlike "network-*") $direct
    $udpVisible = (Get-UdpVia $otherUdp) -eq "time"
    if (-not $udpVisible) { Write-Host "SKIP  UDP leak checks: this machine gets no reply from $ntp, so a leak could not be seen" }

    Write-Host "== route two apps"
    $pin = (Send-Engine "pin_exe" @{ app = $routed; iface = $B }).pin
    $udpPin = (Send-Engine "pin_exe" @{ app = $udp; iface = $C }).pin
    Check "TCP of the routed app leaves through B" ((Get-Via $routed) -eq "network-b") (Get-Via $routed)
    $reply = Get-UdpVia $udp
    Check "UDP of the second app leaves through C" ($reply -eq "network-c") $reply
    $o = Get-Via $other
    Check "an app without a route keeps the default network" ($o -ne "" -and $o -notlike "network-*") $o
    $named = Get-Via $routed "http://www.msftconnecttest.com/connecttest.txt"
    Check "names still resolve for a routed app" ($named -eq "network-b") $named
    $count = (Send-Engine "counters" @{ bindings = @($pin.id) }).bindings.($pin.id)
    Check "traffic of the route is counted" ($count.rx_bytes -gt 0 -and $count.tx_bytes -gt 0) ($count | ConvertTo-Json -Compress)

    Write-Host "== live move"
    $stream = Start-Stream $routed "network-b"
    $null = Send-Engine "move_route" @{ id = $pin.id; iface = $C }
    Check "the open connection ends on a move" ($stream.WaitForExit(8000)) "still open after 8 s"
    Check "new connections use C" ((Get-Via $routed) -eq "network-c")
    if (-not $stream.HasExited) { $stream.Kill() }

    $null = Send-Engine "set_settings" @{ reconnect_on_move = $false }
    $stream = Start-Stream $routed "network-c"
    $null = Send-Engine "move_route" @{ id = $pin.id; iface = $B }
    Check "with the setting off the open connection stays" (-not $stream.WaitForExit(3000))
    Check "with the setting off new connections still move" ((Get-Via $routed) -eq "network-b")
    if (-not $stream.HasExited) { $stream.Kill() }
    $null = Send-Engine "set_settings" @{ reconnect_on_move = $true }

    Write-Host "== the networks go away"
    $stream = Start-Stream $routed "network-b"
    Stop-Net $B
    $leak = Get-Via $routed
    Check "nothing leaks the moment the network goes" ($leak -eq "") $leak
    Check "the open connection ends with its network" ($stream.WaitForExit(8000)) "still open after 8 s"
    if (-not $stream.HasExited) { $stream.Kill() }
    Stop-Net $C
    Check "both routes wait" (Wait-Until { (Get-Pin $pin.id).waiting -and (Get-Pin $udpPin.id).waiting })
    $leak = Get-Via $routed
    Check "a waiting app is blocked, no TCP leaks" ($leak -eq "") $leak
    if ($udpVisible) {
        $leak = Get-UdpVia $udp
        Check "a waiting app is blocked, no UDP leaks" ($leak -eq "") $leak
    }
    $o = Get-Via $other
    Check "other apps are not affected" ($o -ne "" -and $o -notlike "network-*") $o
    Start-Net $B "network-b" "10.77.1.2"
    Start-Net $C "network-c" "10.77.2.2"
    Check "the TCP route comes back with its network" (Wait-Until { (Get-Via $routed) -eq "network-b" } 20)
    Check "the UDP route comes back with its network" (Wait-Until { (Get-UdpVia $udp) -eq "network-c" } 20)
    # A VPN that reconnects at once: its route may not even have started to wait.
    Stop-Net $B
    Start-Net $B "network-b" "10.77.1.2"
    Check "the route works after a quick reconnect" (Wait-Until { (Get-Via $routed) -eq "network-b" } 20)

    Write-Host "== service restart"
    Restart-Engine
    Check "the route survives a service restart" (Wait-Until { (Get-Via $routed) -eq "network-b" })
    # What happens at every sign-in: the engine is up before the VPN.
    Stop-Net $B
    Restart-Engine
    $leak = Get-Via $routed
    Check "a restarted engine blocks the app while its network is missing" ($leak -eq "") $leak
    Start-Net $B "network-b" "10.77.1.2"
    Check "the route works once its network appears" (Wait-Until { (Get-Via $routed) -eq "network-b" } 20)
    $starts = @(try { Get-Content $log -ErrorAction Stop | Select-String "engine .* starting" } catch { Write-Host $_ })
    Check "every engine start is in the log" ($starts.Count -eq 3) "$($starts.Count) of 3"

    Write-Host "== restore off"
    $null = Send-Engine "set_route_options" @{ id = $udpPin.id; restore = $false }
    Stop-Net $C
    Check "with restore off the route is removed" (Wait-Until { $null -eq (Get-Pin $udpPin.id) })
    if ($udpVisible) { Check "its app is back on the default network" (Wait-Until { (Get-UdpVia $udp) -eq "time" }) }

    Write-Host "== remove the route"
    $null = Send-Engine "remove_route" @{ id = $pin.id }
    $o = Get-Via $routed
    Check "a removed route puts the app back on the default network" ($o -ne "" -and $o -notlike "network-*") $o
    Check "the capture adapter closes when nothing is routed" (Wait-Until { -not (Send-Engine "status").tun_up })
    Check "no InterMux adapter is left" ($null -eq (Get-NetAdapter -Name "InterMux" -ErrorAction SilentlyContinue))

    Stop-Service InterMuxEngine -Force
    $left = @(Get-NetRoute -ErrorAction SilentlyContinue | Where-Object { $_.InterfaceAlias -eq "InterMux" -or ($_.DestinationPrefix -eq "0.0.0.0/0" -and $_.InterfaceAlias -like "E2E*") })
    Check "no route is left behind" ($left.Count -eq 0) ($left | Out-String)
} catch {
    Write-Host "ERROR $_"
    Write-Host $_.ScriptStackTrace
    $script:failed += "the script stopped early"
} finally {
    foreach ($p in $script:nets.Values) { if ($p -and -not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } }
    Stop-Service InterMuxEngine -Force -ErrorAction SilentlyContinue
    if ($script:failed.Count) {
        Write-Host "== engine.log"
        try { Get-Content $log -Tail 60 -ErrorAction Stop | Write-Host } catch { Write-Host "cannot read it: $_" }
    }
    sc.exe delete InterMuxEngine | Out-Null
}
if ($script:failed.Count) {
    Write-Host "`n$($script:failed.Count) failed:"; $script:failed | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host "`nAll routing checks passed."
exit 0
