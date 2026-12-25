# Tests get/install.ps1 without the network: installs dist\InterMux.exe from a pretend release, then
# uninstalls it. Needs an administrator and the InterMuxEngine service installed (InterMux.exe --setup).
param([string]$Exe = "$PSScriptRoot\..\dist\InterMux.exe")

$ErrorActionPreference = 'Stop'
$global:TestExe = (Resolve-Path $Exe).Path   # global: seen from inside the installer
$Installer = "$PSScriptRoot\..\get\install.ps1"
$Dir = "$env:LOCALAPPDATA\Programs\InterMux"
$Key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\InterMux'
$Lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'InterMux.lnk'

function Assert($ok, $what) { if (-not $ok) { throw "FAILED: $what" }; Write-Host "ok: $what" }
function Get-Engine { Get-Service -Name InterMuxEngine -ErrorAction SilentlyContinue }

# These functions replace the cmdlets of the same name in the installer too.
function Invoke-RestMethod {
    $digest = 'sha256:' + (Get-FileHash -Algorithm SHA256 -LiteralPath $global:TestExe).Hash
    foreach ($tag in 'linux-v9.9.9-beta.3', 'linux-v9.9.9-beta.2.1', 'v9.9.8') {
        [pscustomobject]@{ tag_name = $tag; draft = $false; assets = @(
            [pscustomobject]@{ name = 'InterMux.exe'; digest = $digest; browser_download_url = "test:$tag" }) }
    }
}
function Invoke-WebRequest { param([switch]$UseBasicParsing, $Headers, $Uri, $OutFile) $global:TestAsked = $Uri; Copy-Item $global:TestExe $OutFile }

# The spellings a user or the update notice may use, and the newest one without a name.
foreach ($case in @(@('9.9.9-beta.2.1', 'linux-v9.9.9-beta.2.1'), @('linux-v9.9.9-beta.2.1', 'linux-v9.9.9-beta.2.1'),
                    @('v9.9.8', 'v9.9.8'), @('', 'linux-v9.9.9-beta.3'))) {
    & $Installer -Version $case[0]
    Assert ($global:TestAsked -eq "test:$($case[1])") "version '$($case[0])' installs $($case[1])"
}
Assert ((Get-ItemProperty $Key).DisplayVersion -eq '9.9.9-beta.3') 'Installed apps shows the plain version'
Assert ((Test-Path "$Dir\InterMux.exe") -and (Test-Path $Lnk)) 'the program and its shortcut are there'
$unknown = $false
try { & $Installer -Version 1.2.3 } catch { $unknown = "$_" -like 'No release 1.2.3*' }
Assert $unknown 'an unknown version is refused'

# An app that cannot remove its service, as when the user answers No: everything stays.
Assert (Get-Engine) 'the service is installed'
$installed = "$env:ProgramFiles\InterMux\InterMux.exe"
Move-Item $installed "$installed.aside"
Copy-Item "$env:SystemRoot\System32\where.exe" $installed
try { $said = & $Installer -Uninstall 6>&1 | Out-String } finally {
    Remove-Item $installed -Force
    Move-Item "$installed.aside" $installed
}
Assert ($said -like '*InterMux was not removed*') 'a refused uninstall says so'
Assert ((Get-Engine) -and (Test-Path "$Dir\InterMux.exe") -and (Test-Path $Key) -and (Test-Path $Lnk)) 'a refused uninstall removes nothing'

# The saved uninstaller, started the way "Installed apps" does.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$Dir\uninstall.ps1"
Assert (-not (Get-Engine)) 'uninstalling removes the service'
Assert (-not ((Test-Path $Dir) -or (Test-Path $Key) -or (Test-Path $Lnk))) 'uninstalling removes the program, its shortcut and its entry'

# Without the service (never set up), -Uninstall asks for nothing.
& $Installer
& $Installer -Uninstall
Assert (-not ((Test-Path $Dir) -or (Test-Path $Key) -or (Test-Path $Lnk))) '-Uninstall works without the service'
