<#
.SYNOPSIS
What a user without administrator rights can do with the installed engine: talk to it, see and
change their own routes, and nothing else. Made for CI, for Windows PowerShell 5.1: it makes a user
account for the test and removes it again. Run it as administrator on a machine you can throw away,
with the InterMuxEngine service installed.

Prints one line at the end, "NORMAL USER: ok", "NORMAL USER: failed" (exit code 1) or "NORMAL USER:
could not be tried", when Windows does not let a new user start a program here.
#>
$ErrorActionPreference = "Stop"
$user = "intermux-test"
$work = Join-Path $env:ProgramData "intermux-normal-user"   # users may read what is made here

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
'@

# What the normal user runs. Its arguments: the id of the administrator's route, their SID, an adapter.
$child = $common + @'

$adminPin, $adminSid, $adapter = $args
function Refused([string]$Name, $Reply) {
    Check $Name (-not $Reply.ok -and $Reply.error.code -eq "permission_denied") ($Reply | ConvertTo-Json -Compress -Depth 8)
}
function Fails([string]$Name, [scriptblock]$Do) {
    $said = ""
    try { $said = & $Do 2>&1 | Out-String; $ok = $false } catch { $e = $_.Exception; while ($e.InnerException) { $e = $e.InnerException }; $said = "$($e.GetType().Name): $($e.Message)"; $ok = $e -is [System.UnauthorizedAccessException] }
    Check $Name $ok $said
}
try {
    $me = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    $isAdmin = (New-Object System.Security.Principal.WindowsPrincipal($me)).IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)
    Check "this is a normal user" (-not $isAdmin -and $me.User.Value -ne $adminSid) $me.Name
    $reply = Ask "ping"
    Check "the engine answers" ($reply.ok -and $reply.data.pong) ($reply | ConvertTo-Json -Compress)
    Check "the pipe belongs to administrators" ($script:owner -in "S-1-5-18", "S-1-5-32-544") $script:owner

    Check "the administrator's route is not shown" (@(Pins).Count -eq 0) (@(Pins) | ConvertTo-Json -Compress)
    $app = "$env:SystemRoot\System32\where.exe"
    $reply = Ask "pin_exe" @{ app = $app; iface = $adapter }
    Check "a route of one's own can be made" $reply.ok ($reply | ConvertTo-Json -Compress -Depth 8)
    $pins = @(Pins)
    Check "one's own route is shown, and no other" ($pins.Count -eq 1 -and $pins[0].app -eq $app) ($pins | ConvertTo-Json -Compress)
    $seen = (Ask "counters").data.bindings.PSObject.Properties.Name
    Check "the administrator's traffic is not shown" ($seen -notcontains $adminPin) "$seen"

    Refused "the administrator's route cannot be removed" (Ask "remove_route" @{ id = $adminPin })
    Refused "the administrator's route cannot be moved" (Ask "move_route" @{ id = $adminPin; iface = $adapter })
    Refused "the setting for all users cannot be changed" (Ask "set_settings" @{ reconnect_on_move = $false })
    Refused "the engine cannot be ended" (Ask "shutdown")
    $log = Ask "log_tail" @{ log = "engine" }
    Check "the log comes without the administrator" ($log.ok -and $log.data.text -and $log.data.text -notlike "*$adminSid*") "$($log.error.message)"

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

    Check "a reset works" (Ask "reset").ok
    Check "one's own route is gone after it" (@(Pins).Count -eq 0)
} catch {
    Write-Output "FAIL  the checks stopped early: $_ $($_.ScriptStackTrace)"
    $script:failed++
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

$result = "failed"
$why = ""
$pin = $null
. ([scriptblock]::Create($common))
try {
    $adapter = @((Ask "interfaces" @{ include_all = $true }).data.interfaces | Where-Object bindable)[0].name
    $reply = Ask "pin_exe" @{ app = "$env:SystemRoot\System32\curl.exe"; iface = $adapter }
    if (-not $reply.ok) { throw "the administrator's own route failed: $($reply.error.message)" }
    $pin = $reply.data.pin.id

    $result = "could not be tried"   # until the new user's program has said something
    New-Item -ItemType Directory -Force $work | Out-Null
    Set-Content (Join-Path $work "child.ps1") $child -Encoding UTF8
    $password = New-Password
    Get-LocalUser $user -ErrorAction SilentlyContinue | Remove-LocalUser
    New-LocalUser $user -Password $password -Description "Test of InterMux, removed at its end" | Out-Null
    Add-LocalGroupMember -SID "S-1-5-32-545" -Member $user

    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
    $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $info.Arguments = "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$work\child.ps1`" $pin $sid `"$adapter`""
    $info.UserName = $user
    $info.Domain = $env:COMPUTERNAME
    $info.Password = $password
    $info.WorkingDirectory = $env:SystemRoot   # the current folder may be closed to the new user
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($info)
    $out = $process.StandardOutput.ReadToEndAsync()
    $err = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit(180000)) { $process.Kill(); $why = "no end after three minutes" }
    $text = if ($out.Wait(10000)) { $out.Result } else { "" }
    Write-Host $text
    if ($err.Wait(10000) -and $err.Result) { Write-Host $err.Result }
    if ($text -match '(?m)^(PASS|FAIL)  ') {
        # The program ran, so from here on a fault is InterMux's, or this script's.
        $result = "failed"
        if ($text -match '(?m)^DONE 0\s*$') {
            Check "the administrator's route is still there" (@(Pins | Where-Object { $_.id -eq $pin }).Count -eq 1) | Write-Host
            if ($script:failed -eq 0) { $result = "ok" }
        }
    } elseif (-not $why) {
        $why = "the user's program ended with $($process.ExitCode) and said nothing"
    }
} catch {
    $why = "$_"
} finally {
    if ($pin) { try { $null = Ask "remove_route" @{ id = $pin } } catch { Write-Host "the route stays: $_" } }
    Get-LocalUser $user -ErrorAction SilentlyContinue | Remove-LocalUser -ErrorAction Continue
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
if ($result -eq "could not be tried") { Write-Host "::warning::the checks as a normal user did not run: $why" }
Write-Host "NORMAL USER: $result $(if ($why) { "($why)" })"
if ($env:GITHUB_OUTPUT) { Add-Content $env:GITHUB_OUTPUT "result=$result" -Encoding ASCII }
if ($result -eq "failed") { exit 1 }
exit 0
