<#
.SYNOPSIS
Prints what the engine and setup left in ProgramData, for a CI run that failed. The machine is a
throw-away one, so the logs hold nothing but its own data. Run as administrator.
#>
$ErrorActionPreference = "Continue"
sc.exe queryex InterMuxEngine
foreach ($folder in Get-ChildItem $env:ProgramData -Directory -Force -Filter "InterMux*") {
    Write-Host "== $($folder.FullName)"
    icacls.exe $folder.FullName /T /C
    foreach ($name in "setup.log", "setup-result.txt", "logs\engine.log") {
        $file = Join-Path $folder.FullName $name
        if (-not (Test-Path -LiteralPath $file)) { continue }
        Write-Host "-- $file"
        try { Get-Content -LiteralPath $file -Tail 100 -ErrorAction Stop | Write-Host } catch { Write-Host "cannot read it: $_" }
    }
}
exit 0
