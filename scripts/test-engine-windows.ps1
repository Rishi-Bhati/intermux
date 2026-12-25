<#
.SYNOPSIS
Runs Go tests of the engine and shows all of their output, so that a failure can be understood
without a second run. A test that skips itself for want of administrator rights counts as failed.
.EXAMPLE
./scripts/test-engine-windows.ps1 ./internal/ipc
./scripts/test-engine-windows.ps1 -Except ipc,safedir    # every package but these
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [string[]]$Except = @(),
    [Parameter(ValueFromRemainingArguments)] [string[]]$Packages = @()
)
$ErrorActionPreference = "Stop"
Push-Location (Join-Path $PSScriptRoot "..\windows\engine")
try {
    if ($Except.Count) {
        $Packages = @(go list ./...) -notmatch "/internal/($($Except -join '|'))(/|$)"
        if ($LASTEXITCODE -ne 0) { throw "go list failed" }
    }
    if (-not $Packages.Count) { throw "no packages to test" }
    go test -count=1 -v -timeout 5m @Packages | Tee-Object -Variable lines
    $code = $LASTEXITCODE
} finally {
    Pop-Location
}
$failed = @($lines -match '^\s*--- FAIL: |^FAIL\s|^panic: ')
$skipped = @($lines -match 'needs administrator rights')
if ($failed.Count) { Write-Host "`n== failed"; $failed | ForEach-Object { Write-Host $_ } }
if ($code -ne 0) { throw "go test failed with exit code $code" }
if ($skipped.Count) { throw "$($skipped.Count) tests skipped themselves: this is no administrator" }
Write-Host "`n$(@($lines -match '^--- PASS: ').Count) tests passed"
