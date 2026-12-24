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
$B = "E2E VPN B"
$C = "E2E VPN C"
$script:failed = @()
$script:nets = @{}

function Send-Engine([string]$Action, [hashtable]$Params = @{}) {
    # FILE_GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES: the pipe refuses GENERIC_WRITE.
    $rights = [System.IO.Pipes.PipeAccessRights]0x0012018B
    $pipe = New-Object System.IO.Pipes.NamedPipeClientStream(".", "InterMux\engine", $rights,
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
    Copy-Item "$env:SystemRoot\System32\curl.exe" $routed -Force
    Copy-Item "$env:SystemRoot\System32\curl.exe" $other -Force
    Copy-Item $Fakenet $udp -Force

    Write-Host "== networks"
    Start-Net $B "network-b" "10.77.1.2"
    Start-Net $C "network-c" "10.77.2.2"

    Write-Host "== engine service"
    New-Service -Name InterMuxEngine -BinaryPathName "`"$installDir\intermux-net.exe`" service run" -StartupType Manual | Out-Null
    Start-Service InterMuxEngine
    Check "the engine answers" (Wait-Until { try { (Send-Engine "ping").pong } catch { $false } } 20)

    $nics = (Send-Engine "interfaces" @{ include_all = $true }).interfaces
    $nics | Format-Table name, description, kind, up, bindable, default_route -AutoSize | Out-String -Width 200 | Write-Host
    $default = $nics | Where-Object { $_.default_route -and $_.name -notlike "E2E*" } | Select-Object -First 1
    Check "the machine's own network can be routed to" ($null -ne $default -and $default.bindable) "$($default.name)"
    Check "both simulated networks can be routed to" (@($nics | Where-Object { $_.name -like "E2E*" -and $_.bindable }).Count -eq 2)

    $direct = Get-Via $other
    Check "before any route the app uses the default network" ($direct -ne "" -and $direct -notlike "network-*") $direct

    Write-Host "== route two apps"
    $pin = (Send-Engine "pin_exe" @{ app = $routed; iface = $B }).pin
    $udpPin = (Send-Engine "pin_exe" @{ app = $udp; iface = $C }).pin
    Check "TCP of the routed app leaves through B" ((Get-Via $routed) -eq "network-b") (Get-Via $routed)
    $reply = (& $udp udp "1.1.1.1:7777" 2>&1 | Out-String).Trim()
    Check "UDP of the second app leaves through C" ($reply -eq "network-c") $reply
    $o = Get-Via $other
    Check "an app without a route keeps the default network" ($o -ne "" -and $o -notlike "network-*") $o
    $named = Get-Via $routed "http://www.msftconnecttest.com/connecttest.txt"
    Check "names still resolve for a routed app" ($named -eq "network-b") $named
    $count = (Send-Engine "counters" @{ bindings = @($pin.id) }).bindings.($pin.id)
    Check "traffic of the route is counted" ($count.rx_bytes -gt 0 -and $count.tx_bytes -gt 0) ($count | ConvertTo-Json -Compress)

    Write-Host "== live move"
    $stream = Start-Process -FilePath $routed -PassThru -WindowStyle Hidden -ArgumentList "-s", "-N", "-4", "${url}stream" `
        -RedirectStandardOutput (Join-Path $work "stream.txt")
    $null = $stream.Handle   # keeps the exit code readable
    Check "a long download runs on B" (Wait-Until { (Get-Content (Join-Path $work "stream.txt") -ErrorAction SilentlyContinue) -contains "network-b" })
    $null = Send-Engine "move_route" @{ id = $pin.id; iface = $C }
    Check "the open connection ends on a move" ($stream.WaitForExit(8000)) "still open after 8 s"
    Check "new connections use C" ((Get-Via $routed) -eq "network-c")
    if (-not $stream.HasExited) { $stream.Kill() }

    $null = Send-Engine "set_settings" @{ reconnect_on_move = $false }
    $stream = Start-Process -FilePath $routed -PassThru -WindowStyle Hidden -ArgumentList "-s", "-N", "-4", "${url}stream" `
        -RedirectStandardOutput (Join-Path $work "stream2.txt")
    $null = Wait-Until { (Get-Content (Join-Path $work "stream2.txt") -ErrorAction SilentlyContinue) -contains "network-c" }
    $null = Send-Engine "move_route" @{ id = $pin.id; iface = $B }
    Check "with the setting off the open connection stays" (-not $stream.WaitForExit(3000))
    Check "with the setting off new connections still move" ((Get-Via $routed) -eq "network-b")
    if (-not $stream.HasExited) { $stream.Kill() }
    $null = Send-Engine "set_settings" @{ reconnect_on_move = $true }

    Write-Host "== the network goes away"
    Stop-Net $B
    Check "the route waits" (Wait-Until { (Get-Pin $pin.id).waiting })
    $leak = Get-Via $routed
    Check "a waiting app is blocked, nothing leaks" ($leak -eq "") $leak
    $o = Get-Via $other
    Check "other apps are not affected" ($o -ne "" -and $o -notlike "network-*") $o
    Start-Net $B "network-b" "10.77.1.2"
    Check "the route comes back with its network" (Wait-Until { (Get-Via $routed) -eq "network-b" } 20)

    Write-Host "== service restart"
    Restart-Service InterMuxEngine -Force
    $null = Wait-Until { try { (Send-Engine "ping").pong } catch { $false } } 20
    Check "the route survives a service restart" ((Get-Via $routed) -eq "network-b")

    Write-Host "== restore off"
    $null = Send-Engine "set_route_options" @{ id = $udpPin.id; restore = $false }
    Stop-Net $C
    Check "with restore off the route is removed" (Wait-Until { $null -eq (Get-Pin $udpPin.id) })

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
    if ($script:failed.Count -and (Test-Path $log)) { Write-Host "== engine.log"; Get-Content $log -Tail 60 | Write-Host }
    sc.exe delete InterMuxEngine | Out-Null
}
if ($script:failed.Count) {
    Write-Host "`n$($script:failed.Count) failed:"; $script:failed | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Host "`nAll routing checks passed."
exit 0
