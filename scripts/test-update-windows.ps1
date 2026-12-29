<#
.SYNOPSIS
Tests on a real Windows machine that an update from 3.0.0-beta.2.1 keeps the saved routes, that setup
uses a folder in ProgramData only when it belongs to administrators and only they may write it, and
that InterMux can be installed again after an uninstall. Made for CI: run it as administrator on a
machine you can throw away. A test network (windows/engine/e2e/fakenet) is the network of the saved
route: it answers every request with its name.
#>
param(
    [string]$Exe = "$PSScriptRoot\..\dist\InterMux.exe",
    [string]$Fakenet = "$PSScriptRoot\..\dist\testnet\fakenet.exe"   # with wintun.dll next to it
)

$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path $Exe).Path
$folder = Join-Path $env:ProgramData "InterMux"
$oldUrl = "https://github.com/Rishi-Bhati/intermux/releases/download/linux-v3.0.0-beta.2.1/InterMux.exe"
$oldHash = "e62c4abf1ba9c6f049c398cec208747757342d1d60406692fd5d581ccefb751c"
$newPipe = "ProtectedPrefix\Administrators\InterMux\engine"
$app = "$env:SystemRoot\System32\curl.exe"
$network = "E2E VPN B"
$temp = [IO.Path]::GetTempPath().TrimEnd("\")

function Assert($ok, $what) { if (-not $ok) { throw "FAILED: $what" }; Write-Host "ok: $what" }

function Send-Engine([string]$Pipe, [string]$Action, [hashtable]$Params = @{}) {
    $client = New-Object System.IO.Pipes.NamedPipeClientStream(".", $Pipe, [System.IO.Pipes.PipeAccessRights]0x0012018B,
        [System.IO.Pipes.PipeOptions]::None, [System.Security.Principal.TokenImpersonationLevel]::Identification,
        [System.IO.HandleInheritability]::None)
    try {
        $client.Connect(10000)
        $bytes = [System.Text.Encoding]::UTF8.GetBytes((@{ v = 1; action = $Action; params = $Params } | ConvertTo-Json -Compress -Depth 8) + "`n")
        $client.Write($bytes, 0, $bytes.Length)
        $client.Flush()
        $r = (New-Object System.IO.StreamReader($client, [System.Text.Encoding]::UTF8)).ReadLine() | ConvertFrom-Json
    } finally { $client.Dispose() }
    if (-not $r.ok) { throw "$Action failed: $($r.error.code): $($r.error.message)" }
    return $r.data
}

function Invoke-InterMux([string]$File, [string[]]$Arguments) {
    # What it prints has the reason when setup stops before it has a log.
    $p = Start-Process -FilePath $File -ArgumentList $Arguments -Wait -PassThru -RedirectStandardOutput "$temp\intermux.out" -RedirectStandardError "$temp\intermux.err"
    Get-Content "$temp\intermux.out", "$temp\intermux.err" -ErrorAction SilentlyContinue | Write-Host
    if ($p.ExitCode -ne 0) { throw "$Arguments exited with $($p.ExitCode)" }
}

# The network that $app reaches, by the answer it gets.
function Get-Network {
    foreach ($i in 1..10) {
        $answer = (& $app -s -4 --connect-timeout 4 --max-time 8 http://1.1.1.1/ | Out-String).Trim()
        if ($answer -like "network-*") { return $answer }
        Start-Sleep -Seconds 1
    }
    return "no test network"
}

# Also a folder with an empty access list.
function Remove-Folder([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    takeown.exe /F $Path /A /R /SKIPSL /D Y 2>&1 | Out-Null
    icacls.exe $Path /reset /T /C /L /Q 2>&1 | Out-Null
    cmd.exe /c rmdir /s /q $Path
    if (Test-Path -LiteralPath $Path) { Write-Host "INFO  $Path stays" }
}

function Get-Replaced { @(Get-ChildItem $env:ProgramData -Directory -Filter "InterMux.replaced-*" -Force) }

# The folder and everything in it belongs to administrators, and no user can change it.
function Assert-Safe($what) {
    foreach ($item in @(Get-Item $folder -Force) + @(Get-ChildItem $folder -Recurse -Force)) {
        $acl = Get-Acl -LiteralPath $item.FullName
        $owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
        if ($owner -notin "S-1-5-18", "S-1-5-32-544") { throw "FAILED: ${what}: $($item.FullName) belongs to $owner" }
        foreach ($rule in $acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])) {
            if ($rule.IdentityReference.Value -notin "S-1-5-18", "S-1-5-32-544") { throw "FAILED: ${what}: $($rule.IdentityReference) may use $($item.FullName)" }
        }
    }
    Write-Host "ok: $what"
}

$old = Join-Path $temp "InterMux-beta.2.1.exe"
$elsewhere = Join-Path $temp "intermux-elsewhere"

# A saved route in the folder.
function Add-SavedRoute {
    @{ version = 1; routes = @(@{ kind = "pin"; id = "saved"; iface = $nic.name; app = $app }) } | ConvertTo-Json -Depth 5 |
        Set-Content (Join-Path $folder "routes-state.json") -Encoding ascii
}

$done = $false
$net = $null
try {
    Write-Host "== the test network"
    $net = Start-Process -FilePath (Resolve-Path $Fakenet).Path -PassThru -WindowStyle Hidden -ArgumentList "serve", "`"$network`"", "network-b", "10.77.1.2" `
        -RedirectStandardOutput "$temp\net.out" -RedirectStandardError "$temp\net.err"
    $ready = $false
    foreach ($i in 1..60) { if ((Get-Content "$temp\net.out" -ErrorAction SilentlyContinue) -contains "ready") { $ready = $true; break }; Start-Sleep -Milliseconds 500 }
    Assert $ready "the test network is up $(Get-Content "$temp\net.err" -ErrorAction SilentlyContinue)"

    Write-Host "== update from 3.0.0-beta.2.1"
    $ProgressPreference = "SilentlyContinue"
    Invoke-WebRequest -UseBasicParsing $oldUrl -OutFile $old
    Assert ((Get-FileHash $old -Algorithm SHA256).Hash -eq $oldHash) "the old version is the published one"
    Invoke-InterMux $old "--setup"
    $nics = @((Send-Engine "InterMux\engine" "interfaces" @{ include_all = $true }).interfaces)
    $nic = $nics | Where-Object { $_.name -eq $network -and $_.bindable } | Select-Object -First 1
    Assert $nic "3.0.0-beta.2.1 can use the test network, of: $(@($nics | ForEach-Object { "$($_.name) ($($_.bindable))" }) -join ', ')"
    $pin = (Send-Engine "InterMux\engine" "pin_exe" @{ app = $app; iface = $nic.name }).pin
    Invoke-InterMux $Exe "--setup"
    $pins = @((Send-Engine $newPipe "status").pins)
    Assert ($pins.Count -eq 1 -and $pins[0].id -eq $pin.id -and $pins[0].iface -eq $nic.name) "the saved route is still there"
    Assert ((Get-Network) -eq "network-b") "the program still uses the network of its route"
    Assert ((Get-Replaced).Count -eq 0) "the folder stayed in its place"
    Assert (@(Select-String -Path (Join-Path $folder "setup.log") -Pattern "setup of InterMux").Count -ge 2) "setup.log goes on"
    Assert ((Send-Engine $newPipe "log_tail" @{ log = "engine" }).text -like "*engine ready*") "the engine reads its log"
    Assert-Safe "the folder is safe after the update"

    Write-Host "== uninstall, then a folder with another owner"
    $installed = "$env:ProgramFiles\InterMux\InterMux.exe"
    Invoke-InterMux $Exe @("--uninstall", "--quiet")
    Assert (-not (Test-Path $folder)) "uninstalling removes the folder"
    New-Item -ItemType Directory -Force $elsewhere, $folder | Out-Null
    $before = (Get-Acl $elsewhere).Sddl
    Add-SavedRoute
    New-Item -ItemType Junction -Path (Join-Path $folder "logs") -Target $elsewhere | Out-Null
    icacls.exe $folder /setowner "*S-1-5-32-545" | Out-Null   # the group of all users
    Invoke-InterMux $Exe "--setup"
    Assert ((Get-Replaced).Count -eq 1) "the folder was moved aside"
    $told = @((Send-Engine $newPipe "events" @{ since = 0 }).events | Where-Object kind -eq "folder_replaced")
    Assert ($told.Count -eq 1 -and $told[0].folder -eq (Get-Replaced)[0].FullName) "the window hears where it is"
    Assert (-not (Test-Path (Join-Path $folder "replaced.txt"))) "it hears it once"
    Assert (@((Send-Engine $newPipe "status").pins).Where({ $_ }).Count -eq 0) "nothing in it was used"
    Assert ((Get-Acl $elsewhere).Sddl -eq $before -and @(Get-ChildItem $elsewhere).Count -eq 0) "nothing was changed through the junction"
    Assert ((Send-Engine $newPipe "log_tail" @{ log = "setup" }).text -like "*was not InterMux's own*") "setup.log says so"
    Assert-Safe "the new folder is safe"

    Write-Host "== a folder of the administrators that users may write"
    Invoke-InterMux $Exe @("--uninstall", "--quiet")
    Assert (-not (Test-Path $folder)) "uninstalling removes the folder again"
    $aside = (Get-Replaced).Count
    New-Item -ItemType Directory -Force $folder | Out-Null
    Add-SavedRoute
    icacls.exe $folder /grant "*S-1-5-32-545:(OI)(CI)M" | Out-Null
    icacls.exe $folder /setowner "*S-1-5-32-544" /T | Out-Null
    Invoke-InterMux $Exe "--setup"
    Assert ((Get-Replaced).Count -eq $aside + 1) "the folder was moved aside"
    Assert (@((Send-Engine $newPipe "status").pins).Where({ $_ }).Count -eq 0) "nothing in it was used"
    Assert ((Send-Engine $newPipe "log_tail" @{ log = "setup" }).text -like "*can be changed by S-1-*") "setup.log says why"
    Assert-Safe "the new folder is safe"

    Write-Host "== uninstall and install again"
    Invoke-InterMux $Exe @("--uninstall", "--quiet")
    Assert (-not (Test-Path $folder) -and -not (Test-Path $installed)) "uninstalling removes the folder and the program"
    Invoke-InterMux $Exe "--setup"
    Assert (Send-Engine $newPipe "ping").pong "the engine answers"
    Assert-Safe "the folder is safe after a new installation"
    $done = $true
} finally {
    # Nothing stays, also after a failure: the next steps install InterMux themselves.
    if (-not $done) { & "$PSScriptRoot\show-engine-logs.ps1" }
    $p = Start-Process -FilePath $Exe -ArgumentList "--uninstall", "--quiet" -Wait -PassThru
    if ($net -and -not $net.HasExited) { Stop-Process -Id $net.Id -Force -ErrorAction SilentlyContinue; $null = $net.WaitForExit(10000) }
    Get-Replaced | ForEach-Object { Remove-Folder $_.FullName }
    Remove-Folder $folder
    Remove-Item $elsewhere, $old, "$temp\net.out", "$temp\net.err", "$temp\intermux.out", "$temp\intermux.err" -Recurse -Force -ErrorAction SilentlyContinue
    if ($done -and $p.ExitCode -ne 0) { throw "the last uninstall exited with $($p.ExitCode)" }
}
exit 0
