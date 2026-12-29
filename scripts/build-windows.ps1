<#
.SYNOPSIS
Builds dist\InterMux.exe: the Go engine and wintun.dll go inside the Rust executable.
#>
[CmdletBinding()]
param(
    [string]$OutDir = "",
    [switch]$SkipTests   # CI runs the engine's tests in steps of their own
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $root "dist" }
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$work = Join-Path $root "dist\work"
New-Item -ItemType Directory -Path $work -Force | Out-Null

function Invoke-Native([string]$What, [scriptblock]$Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

# The version is the one the Rust crate declares; the engine reports the same text.
$manifest = Get-Content -LiteralPath (Join-Path $root "rust\intermux-ui\Cargo.toml") -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw "No version in rust\intermux-ui\Cargo.toml" }
$version = $Matches[1]
Write-Host "Building InterMux $version"

# 1. wintun.dll (checked against pinned hashes and the WireGuard signature).
& (Join-Path $PSScriptRoot "fetch-wintun.ps1") -Arch amd64 -OutDir $work -Force
if (-not (Test-Path -LiteralPath (Join-Path $work "wintun.dll"))) { throw "wintun.dll was not fetched" }

# 2. The engine.
$engine = Join-Path $work "intermux-net.exe"
Push-Location (Join-Path $root "windows\engine")
try {
    if (-not $SkipTests) { Invoke-Native "go test" { go test -count=1 ./... } }
    $env:CGO_ENABLED = "0"
    $env:GOOS = "windows"
    $env:GOARCH = "amd64"
    $flags = "-s -w -X github.com/Rishi-Bhati/intermux/windows/engine/internal/engine.Version=$version"
    Invoke-Native "go build" { go build -trimpath -ldflags $flags -o $engine ./cmd/intermux-net }
} finally {
    Pop-Location
}

# 3. Third-party notices (embedded compressed in InterMux.exe, written beside it on --setup).
$wintunLic = Join-Path $work "wintun-LICENSE.txt"
if (-not (Test-Path -LiteralPath $wintunLic)) { throw "wintun-LICENSE.txt was not extracted" }
$noticesMd = Join-Path $work "THIRD_PARTY_NOTICES.md"
$noticesGz = Join-Path $work "THIRD_PARTY_NOTICES.md.gz"
Invoke-Native "make-notices" {
    python3 (Join-Path $PSScriptRoot "make-notices.py") `
        --platform windows `
        --repo $root `
        --go-dir (Join-Path $root "windows\engine") `
        --wintun-license $wintunLic `
        --out $noticesMd `
        --gzip-out $noticesGz
}

# 4. The executable, carrying engine, wintun.dll, and compressed notices.
$env:INTERMUX_ENGINE_EXE = $engine
$env:INTERMUX_ENGINE_VERSION = $version
$env:INTERMUX_WINTUN_DLL = Join-Path $work "wintun.dll"
$env:INTERMUX_NOTICES_GZ = $noticesGz
Push-Location (Join-Path $root "rust\intermux-ui")
try {
    Invoke-Native "cargo build" { cargo build --release --locked }
} finally {
    Pop-Location
}
Copy-Item -LiteralPath (Join-Path $root "rust\intermux-ui\target\release\intermux-ui.exe") -Destination (Join-Path $OutDir "InterMux.exe") -Force
Write-Host "Built $(Join-Path $OutDir 'InterMux.exe')"
