<#
.SYNOPSIS
Clicks through the newsletter offer in the real InterMux window, on a machine you can throw away.

The window runs with its own LOCALAPPDATA and INTERMUX_NEWSLETTER_URL pointing at a small
local stand-in for the mailing list (the same answers as android/screens/newsletter.py), so
nothing reaches the real one and nothing of the real user is touched. The story is the one
from the Android test: the card comes at the third opening with a working route, "Maybe
later" brings it back once, three days on, and then never again. After "Don't ask again" or
a sign-up it does not come back. Days pass by moving the dates in newsletter.json into the
past, not by changing the clock. Pictures and report.md land in the -Pictures folder.
Anything unexpected fails the run.

Run as administrator on a throwaway machine (the runner account is one): this installs
InterMux with --setup, starts the test network and a routed test program, and stops only
the processes it started, by their ids. It leaves the installation in place.
#>
param(
    [string]$Exe = "$PSScriptRoot\..\dist\InterMux.exe",
    [string]$Fakenet = "$PSScriptRoot\..\dist\testnet\fakenet.exe",
    [string]$Pictures = "$PSScriptRoot\..\dist\newsletter-pictures",
    [string]$Work = "$env:ProgramData\intermux-newsletter-window",
    [string]$Symbols = "$PSScriptRoot\..\dist\symbols",
    [int]$Port = 8795,
    [int]$SignUps = 10   # how often the sign-up in Settings runs in a row
)
$ErrorActionPreference = "Continue"
$ProgressPreference = "SilentlyContinue"

$script:failed = 0
$script:minChecks = 80   # a full run counts well over 100 (every opening counts three window checks); below this something stopped counting
$script:lostTaps = 0
$script:hangs = 0
$script:openCount = 0
$script:currentPage = "routes"
$script:lastTapElement = $null
$script:lastInvokeMethod = "none"
$script:report = New-Object System.Collections.ArrayList
$script:started = @{}   # role -> process id, only ever stopped by id from here
$script:window = $null
$script:bridge = $null
$script:reading = $null
$script:asked = 0
$network = "E2E VPN B"
$url = "http://1.1.1.1/"
$app = "$Work\routed.exe"
$said = "$Work\out\routed.txt"
$script:appdata = "$Work\appdata"
$CARD = "Hear about new versions"
$LATER = "You can subscribe any time in Settings."
$SETTINGS_SUBTITLE = "Manage routes, the newsletter, updates, and diagnostics."
$EMAIL = "sam@example.com"

function Check([string]$Name, [bool]$Ok, [string]$Detail = "") {
    if ($Ok) {
        Write-Host "PASS  $Name"
        [void]$script:report.Add("- ok: $Name")
    } else {
        Write-Host "MISS  $Name"
        Write-Host "##[warning]$Name"
        [void]$script:report.Add("- **MISSING**: $Name")
        $script:failed++
    }
    return $Ok
}

function Wait-Until([scriptblock]$Condition, [int]$Seconds = 30) {
    $end = (Get-Date).AddSeconds($Seconds)
    do {
        try { if (& $Condition) { return $true } } catch { }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $end)
    try { return [bool](& $Condition) } catch { return $false }
}

# ---- the stand-in list server (same answers as android/screens/newsletter.py, plus a control path) ----

$standinPy = @'
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
PROJECT = "/p/intermux"


class MailingList:
    """What the app asked for, and where its sign-up stands."""

    def __init__(self):
        self.asked, self.state, self.sign_up = [], "not_asked", None

    def answer(self, path, body):
        self.asked.append(path)
        if path == "/v1/config":
            return {"ok": True, "project": {"id": "intermux", "name": "InterMux", "public_signup": True},
                    "prompt_policy": {"first_ask_after_days": 0, "reask_after_days": 30, "max_asks": 2}}
        if path == "/v1/subscribe":
            self.state, self.sign_up = "pending", body
            return {"ok": True, "next": "check_email", "signup_token": "token-of-this-test"}
        if path == "/v1/status":
            return {"ok": True, "state": self.state, "channel": "stable"}
        if path == "/v1/unsubscribe" and body.get("signup_token") == "token-of-this-test":
            self.state = "unsubscribed"
            return {"ok": True}
        return None


server = MailingList()


class Handler(BaseHTTPRequestHandler):
    def reply(self):
        global server
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        raw_path = self.path.split("?")[0]
        try:
            data_in = json.loads(body or b"{}")
        except Exception:
            data_in = {}
        if raw_path.startswith("/__control/"):
            if raw_path == "/__control/asked":
                answer = {"asked": server.asked, "state": server.state, "sign_up": server.sign_up}
            elif raw_path == "/__control/reset":
                server = MailingList()
                answer = {"ok": True}
            elif raw_path == "/__control/confirm":
                server.state = "subscribed"
                answer = {"ok": True}
            else:
                answer = None
        else:
            path = raw_path.removeprefix(PROJECT)
            answer = server.answer(path, data_in)
        data = json.dumps(answer or {"ok": False, "error": "not_found"}).encode("utf-8")
        self.send_response(200 if answer else 404)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = reply

    def log_message(self, *args):
        pass


ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
'@

function Invoke-Control([string]$Path) {
    $r = Invoke-WebRequest -UseBasicParsing -TimeoutSec 10 "http://127.0.0.1:$Port$Path"
    return ($r.Content | ConvertFrom-Json)
}

function Post-Control([string]$Path) {
    $r = Invoke-WebRequest -UseBasicParsing -TimeoutSec 10 -Method Post -ContentType "application/json" -Body "{}" "http://127.0.0.1:$Port$Path"
    return ($r.Content | ConvertFrom-Json)
}

function Get-Asked {
    try { return Invoke-Control "/__control/asked" } catch { return $null }
}

function Start-Standin {
    $py = Get-Command python -ErrorAction SilentlyContinue
    if (-not $py) { $py = Get-Command py -ErrorAction SilentlyContinue }
    if (-not $py) { $py = Get-Command python3 -ErrorAction SilentlyContinue }
    if (-not $py) { throw "no python found for the stand-in server" }
    $file = "$Work\standin.py"
    [System.IO.File]::WriteAllText($file, $standinPy, (New-Object System.Text.UTF8Encoding $false))
    $p = Start-Process -FilePath $py.Source -ArgumentList "`"$file`" $Port" -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput "$Work\server.out" -RedirectStandardError "$Work\server.err"
    $script:started["server"] = $p.Id
    if (-not (Wait-Until { $null -ne (Get-Asked) } 30)) {
        throw "the stand-in server did not answer: $(Get-Content "$Work\server.err" -ErrorAction SilentlyContinue)"
    }
}

# ---- the engine, asked the way the window asks it (as in test-normal-user.ps1) ----

function Open-Bridge {
    $info = New-Object System.Diagnostics.ProcessStartInfo($script:installedExe, "--bridge")
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $script:bridge = [System.Diagnostics.Process]::Start($info)
    $script:started["bridge"] = $script:bridge.Id
    $script:asked = 0
    $script:reading = $null
}

function Close-Bridge {
    if (-not $script:bridge) { return }
    try { $script:bridge.StandardInput.Close() } catch { }
    if (-not $script:bridge.WaitForExit(15000)) { Stop-Process -Id $script:started["bridge"] -Force -ErrorAction SilentlyContinue }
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

function Get-Said { if (Test-Path $said) { try { @(Get-Content $said -ErrorAction Stop | Where-Object { $_ } | Select-Object -Unique) } catch { @() } } else { @() } }
function Clear-Said { if (Test-Path $said) { Remove-Item $said -Force } }

function New-Entry {
    $folder = [Environment]::GetFolderPath("Programs", "Create")
    New-Item -ItemType Directory -Force $folder | Out-Null
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut("$folder\Routed program.lnk")
    $link.TargetPath = $app
    # /stream answers for a minute, then ends (fakenet main_windows.go:127-134): queue it again and again.
    # The addresses live in a curl config file, so the shortcut's arguments stay short.
    $cfgFile = "$Work\routed.curlrc"
    $saidCfg = $said.Replace('\', '/')
    $cfgLines = (1..15 | ForEach-Object { "output = `"$saidCfg`"`nurl = `"${url}stream`"" }) -join "`n"
    [System.IO.File]::WriteAllText($cfgFile, $cfgLines + "`n", (New-Object System.Text.UTF8Encoding $false))
    $link.Arguments = "-s -N -4 --max-time 1800 -K `"$cfgFile`""
    $link.WorkingDirectory = $Work
    $link.Save()
}

function Start-RoutedProgram {
    $null = Tell "kill_app" @{ app = $app }
    Clear-Said
    $null = Tell "start_app" @{ iface = $network; app = $app }
    if (-not (Wait-Until { (Get-Said) -contains "network-b" } 20)) { throw "the routed program was not answered by network-b: $(@(Get-Said) -join ', ')" }
}

function Make-RouteWork {
    # A real route, running: the window's snapshot then shows a routed app.
    Open-Bridge
    try {
        $seen = $null
        $ok = Wait-Until { $script:seen = Tell "snapshot" @{ force = $true }; $script:seen.daemon_connected -and @($script:seen.interfaces | Where-Object { $_.name -eq $network -and $_.bindable }).Count -eq 1 } 30
        if (-not $ok) { throw "the engine is not connected or does not list $network" }
        $row = @((Tell "snapshot" @{ force = $true }).bindings | Where-Object { $_ -and $_.app -eq $app -and $_.iface -eq $network })
        if ($row.Count -eq 0) {
            $made = @(Tell "batch" @{ ops = @(@{ op = "bind"; iface = $network; app = $app; running_policy = "close" }) })[0]
            if (-not $made.ok) { throw "the bind failed: $($made | ConvertTo-Json -Compress -Depth 8)" }
        }
        New-Entry
        Start-RoutedProgram
    } finally {
        Close-Bridge
    }
}

# ---- the window, driven by UI Automation ----

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace NewsletterWin -Name Win -MemberDefinition @"
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, [Out] int[] rect);
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
[DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
[DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr wparam, IntPtr lparam, uint flags, uint milliseconds, out IntPtr result);
[DllImport("dbghelp.dll")] public static extern bool MiniDumpWriteDump(IntPtr process, uint id, IntPtr file, uint type, IntPtr exception, IntPtr user, IntPtr callback);
"@

# A window whose own thread is stuck makes every question to it wait for minutes. Assert-Answering
# asks it for an empty message first; when none of three tries is answered, it saves where every
# thread stands (hang-N.txt and hang-N.dmp), ends the window and the story.
function Test-Answering {
    if (-not $script:window -or $script:window.HasExited) { return $true }
    $h = $script:window.MainWindowHandle
    if ($h -eq [IntPtr]::Zero) { return $true }
    $result = [IntPtr]::Zero
    return [NewsletterWin.Win]::SendMessageTimeout($h, 0, [IntPtr]::Zero, [IntPtr]::Zero, 0, 5000, [ref]$result) -ne [IntPtr]::Zero
}

function Assert-Answering {
    foreach ($try in 1..3) { if (Test-Answering) { return } }
    $script:hangs++
    $id = $script:window.Id
    $null = Check "the window answers" $false "stuck, see hang-$script:hangs.txt"
    Save-Threads "hang-$script:hangs" $id
    Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
    $null = $script:window.WaitForExit(10000)
    $script:window = $null
    throw "the window stopped answering"
}

function Save-Threads([string]$Name, [int]$Id) {
    try {
        $file = [System.IO.File]::Create("$Pictures\$Name.dmp")
        try {
            # Stacks, thread times, handles and the list of modules; not the whole memory.
            $ok = [NewsletterWin.Win]::MiniDumpWriteDump($script:window.Handle, $Id, $file.SafeFileHandle.DangerousGetHandle(), 0x1024, [IntPtr]::Zero, [IntPtr]::Zero, [IntPtr]::Zero)
        } finally { $file.Close() }
        Write-Host "INFO  $Name.dmp written: $ok"
    } catch { Write-Host "INFO  no dump: $_" }
    Copy-Item "$Work\window.err" "$Pictures\$Name-said.txt" -ErrorAction SilentlyContinue
    Get-Content "$Work\window.err" -Tail 60 -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "SAID $_" }
    $script:window.Refresh()
    foreach ($t in $script:window.Threads) { Write-Host "INFO  thread $($t.Id): $($t.ThreadState) $($t.WaitReason) cpu $([int]$t.TotalProcessorTime.TotalMilliseconds) ms" }
    $cdb = "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe"
    if (-not (Test-Path $cdb)) { Write-Host "INFO  no debugger here, only the dump"; return }
    $symbols = "$Symbols;srv*$Work\symbols*https://msdl.microsoft.com/download/symbols"
    $p = Start-Process -FilePath $cdb -PassThru -WindowStyle Hidden -RedirectStandardOutput "$Pictures\$Name.txt" -RedirectStandardError "$Work\cdb.err" `
        -ArgumentList "-z", "`"$Pictures\$Name.dmp`"", "-y", "`"$symbols`"", "-c", "`"!runaway 7; ~*kc 60; q`""
    if (-not $p.WaitForExit(180000)) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
    Get-Content "$Pictures\$Name.txt" -TotalCount 400 -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "STACK $_" }
}

function Get-UiRoot {
    if (-not $script:window -or $script:window.HasExited) { return $null }
    $script:window.Refresh()
    $h = $script:window.MainWindowHandle
    if ($h -eq [IntPtr]::Zero) { return $null }
    Assert-Answering
    try { return [System.Windows.Automation.AutomationElement]::FromHandle($h) } catch { return $null }
}

function Find-All([string]$Name) {
    $root = Get-UiRoot
    if (-not $root) { return @() }
    $cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    $found = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
    $out = @()
    foreach ($e in $found) { $out += $e }
    return $out
}

function Find-Text([string]$Name) {
    $all = Find-All $Name
    if ($all.Count -gt 0) { return $all[0] }
    return $null
}

function Find-Prefix([string]$Prefix) {
    $root = Get-UiRoot
    if (-not $root) { return @() }
    $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    $out = @()
    foreach ($e in $all) { if ($e.Current.Name -like "$Prefix*") { $out += $e } }
    return $out
}

function Find-RowBadge([string]$RowName, [string]$BadgeName) {
    # The badge on the same row as the anchor element (nearest by rectangle), not the first in the window.
    $anchors = @(Find-All $RowName)
    if ($anchors.Count -eq 0) { return $null }
    $ar = $anchors[0].Current.BoundingRectangle
    $acy = $ar.Y + $ar.Height / 2
    $best = $null
    $bestScore = [double]::MaxValue
    foreach ($e in @(Find-All $BadgeName)) {
        $r = $e.Current.BoundingRectangle
        $cy = $r.Y + $r.Height / 2
        $score = [Math]::Abs($cy - $acy) * 10 + [Math]::Abs(($r.X + $r.Width / 2) - ($ar.X + $ar.Width / 2)) / 100.0
        if ($score -lt $bestScore) { $bestScore = $score; $best = $e }
    }
    if ($best) {
        $br = $best.Current.BoundingRectangle
        if ([Math]::Abs(($br.Y + $br.Height / 2) - $acy) -le $ar.Height) { return $best }
    }
    return $null
}

function Wait-RowBadge([string]$RowName, [string]$BadgeName, [int]$Seconds = 30) {
    $end = (Get-Date).AddSeconds($Seconds)
    while ($true) {
        $e = Find-RowBadge $RowName $BadgeName
        if ($e) { return $e }
        if ((Get-Date) -ge $end) { return $null }
        Start-Sleep -Milliseconds 250
    }
}

function Wait-Text([string]$Text, [int]$Seconds = 30) {
    $end = (Get-Date).AddSeconds($Seconds)
    while ($true) {
        $e = Find-Text $Text
        if ($e) { return $e }
        if ((Get-Date) -ge $end) { return $null }
        Start-Sleep -Milliseconds 250
    }
}

function Invoke-Element($El) {
    if (-not $El) { $script:lastInvokeMethod = "none"; return $false }
    try {
        $scroll = $null
        if ($El.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scroll)) { $scroll.ScrollIntoView() }
    } catch { }
    try {
        $invoke = $null
        if ($El.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke)) { $invoke.Invoke(); $script:lastInvokeMethod = "invoke"; return $true }
    } catch { }
    try {
        $r = $El.Current.BoundingRectangle
        $x = [int]($r.X + $r.Width / 2); $y = [int]($r.Y + $r.Height / 2)
        [NewsletterWin.Win]::SetCursorPos($x, $y) | Out-Null
        [NewsletterWin.Win]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 100
        [NewsletterWin.Win]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
        $script:lastInvokeMethod = "mouse"
        return $true
    } catch { $script:lastInvokeMethod = "none"; return $false }
}

function Tap-Name([string]$Name, [int]$Seconds = 30) {
    $el = Wait-Text $Name $Seconds
    $script:lastTapElement = $el
    if (-not $el) { $script:lastInvokeMethod = "none"; return $false }
    return (Invoke-Element $el)
}

function Report-LostTap([string]$Step) {
    $script:lostTaps++
    $desc = "element none, method none"
    $el = $script:lastTapElement
    if ($el) {
        $c = $el.Current
        $desc = "name='$($c.Name)' type=$($c.ControlType.ProgrammaticName) rect=$([int]$c.BoundingRectangle.X),$([int]$c.BoundingRectangle.Y),$([int]$c.BoundingRectangle.Width)x$([int]$c.BoundingRectangle.Height) enabled=$($c.IsEnabled) method=$script:lastInvokeMethod"
    }
    $texts = @()
    try {
        $root = Get-UiRoot
        if ($root) {
            $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
            foreach ($e in $all) { if ($e.Current.Name) { $texts += $e.Current.Name } }
        }
    } catch { }
    Write-Host "INFO  lost tap (${Step}): $desc; page: $(($texts | Select-Object -Unique | Select-Object -First 40) -join ' | ')"
    $null = Save-Picture "tap-$script:lostTaps"
}

function Find-Clickable([string]$Name) {
    $out = @()
    foreach ($e in (Find-All $Name)) {
        try {
            $invoke = $null
            if ($e.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke) -and $e.Current.IsEnabled) { $out += $e }
        } catch { }
    }
    return $out
}

function Scroll-To([string]$Name) {
    $end = (Get-Date).AddSeconds(60)
    while ($true) {
        $e = Find-Text $Name
        if ($e) {
            try {
                $scroll = $null
                if ($e.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scroll)) { $scroll.ScrollIntoView() }
            } catch { }
            $again = Find-Text $Name
            if ($again -and -not $again.Current.IsOffscreen) { return $true }
        }
        if ((Get-Date) -ge $end) { return $false }
        Start-Sleep -Milliseconds 250
    }
}

function Save-Picture([string]$Name) {
    Assert-Answering
    try {
        $r = New-Object int[] 4
        if (-not [NewsletterWin.Win]::GetWindowRect($script:window.MainWindowHandle, $r)) { return $false }
        $picture = New-Object System.Drawing.Bitmap(($r[2] - $r[0]), ($r[3] - $r[1]))
        $canvas = [System.Drawing.Graphics]::FromImage($picture)
        $dc = $canvas.GetHdc()
        $ok = [NewsletterWin.Win]::PrintWindow($script:window.MainWindowHandle, $dc, 2)
        $canvas.ReleaseHdc($dc)
        $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        Write-Host "INFO  picture $Name`: window $($r[2] - $r[0])x$($r[3] - $r[1]) at $($r[0]),$($r[1]), screen $($screen.Width)x$($screen.Height), picture $($picture.Width)x$($picture.Height)"
        $picture.Save("$Pictures\$Name.png", [System.Drawing.Imaging.ImageFormat]::Png)
        $canvas.Dispose(); $picture.Dispose()
        return [bool]$ok
    } catch { Write-Host "INFO  no picture '$Name': $_"; return $false }
}

function Wait-Counted {
    $path = "$env:LOCALAPPDATA\InterMux\ui.json"
    $ok = Wait-Until {
        try {
            $j = [System.IO.File]::ReadAllText($path) | ConvertFrom-Json
            $j.opens -eq $script:openCount -and $j.page -eq $script:currentPage
        } catch { $false }
    } 15
    if (-not $ok) {
        $text = "missing"
        try { $text = [System.IO.File]::ReadAllText($path) } catch { }
        $null = Check "the opening is counted" $false "ui.json: $text"
    }
    return $ok
}

function Print-StateInfo([string]$Step) {
    $uiText = "missing"
    try { $uiText = [System.IO.File]::ReadAllText("$env:LOCALAPPDATA\InterMux\ui.json") } catch { }
    Write-Host "INFO  state at $Step`: ui.json: $uiText"
    $texts = @()
    try {
        $root = Get-UiRoot
        if ($root) {
            $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
            foreach ($e in $all) { if ($e.Current.Name) { $texts += $e.Current.Name } }
        }
    } catch { }
    Write-Host "INFO  visible texts at $Step`: $(($texts | Select-Object -Unique | Select-Object -First 40) -join ' | ')"
}

function Open-Window([string]$When) {
    $script:currentPage = "routes"
    try {
        $pre = [System.IO.File]::ReadAllText("$env:LOCALAPPDATA\InterMux\ui.json") | ConvertFrom-Json
        if ($pre.page) { $script:currentPage = $pre.page }
    } catch { }
    if ($script:currentPage -eq "vpn") { $script:currentPage = "routes" }
    # What the window says about accessibility and about a crash of its own lands in window.err.
    $env:RUNE_A11Y_LOG = "1"; $env:RUST_BACKTRACE = "1"
    $script:window = Start-Process -FilePath $script:installedExe -PassThru -RedirectStandardError "$Work\window.err" -RedirectStandardOutput "$Work\window.out"
    Remove-Item Env:RUNE_A11Y_LOG, Env:RUST_BACKTRACE
    $script:started["window"] = $script:window.Id
    $null = $script:window.Handle
    $ok = Wait-Until { $script:window.Refresh(); $script:window.HasExited -or $script:window.MainWindowHandle -ne [IntPtr]::Zero } 60
    if ($script:window.HasExited) { $null = Check "the window opens $When" $false "InterMux.exe ended with $($script:window.ExitCode)"; $script:window = $null; return $false }
    if (-not (Check "the window opens $When" ($script:window.MainWindowHandle -ne [IntPtr]::Zero) "no window after a minute")) { return $false }
    $script:openCount++
    $id = $script:window.Id
    $null = Check "the window starts its helper $When" (Wait-Until { @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$id" | Where-Object { $_.CommandLine -like '*--bridge*' }).Count -eq 1 } 30) "no --bridge process"
    Check "the window stays open and answers $When" (Wait-Until { $script:window.Refresh(); -not $script:window.HasExited -and $script:window.Responding } 30) "it ended or hangs" | Out-Null
    try {
        $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $fitW = [Math]::Max(320, $screen.Width - 16)
        $fitH = [Math]::Max(240, $screen.Height - 16)
        [NewsletterWin.Win]::SetWindowPos($script:window.MainWindowHandle, [IntPtr]::Zero, 0, 0, $fitW, $fitH, 0x0004 -bor 0x0010) | Out-Null
        $fit = Wait-Until {
            $wr = New-Object int[] 4
            $null = [NewsletterWin.Win]::GetWindowRect($script:window.MainWindowHandle, $wr)
            $wr[0] -ge 0 -and $wr[1] -ge 0 -and $wr[2] -le $screen.Right -and $wr[3] -le $screen.Bottom
        } 10
        if (-not $fit) {
            $wr = New-Object int[] 4
            $null = [NewsletterWin.Win]::GetWindowRect($script:window.MainWindowHandle, $wr)
            Write-Host "INFO  window kept size $($wr[2] - $wr[0])x$($wr[3] - $wr[1]) at $($wr[0]),$($wr[1]) (screen $($screen.Width)x$($screen.Height))"
        }
    } catch { }
    return $true
}

function Close-Window([string]$When) {
    if (-not $script:window) { return }
    $null = Wait-Counted
    $id = $script:started["window"]
    $asked = $false
    try { $asked = $script:window.CloseMainWindow() } catch { }
    $gone = $script:window.WaitForExit(20000)
    $null = Check "the window closes $When" ($asked -and $gone -and $script:window.ExitCode -eq 0) "asked: $asked, gone: $gone"
    if (-not $gone) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
    $script:window = $null
}

function Close-WindowQuiet {
    if (-not $script:window) { return }
    $null = Wait-Counted
    try { $null = $script:window.CloseMainWindow() } catch { }
    if (-not $script:window.WaitForExit(20000)) { Stop-Process -Id $script:started["window"] -Force -ErrorAction SilentlyContinue }
    $script:window = $null
}

function Wait-Routes {
    $el = Wait-Text "Network routes" 10
    if (-not $el) {
        # The window may have been left on Settings by an earlier opening: go to Routes first.
        $null = Tap-Name "Routes" 10
        $el = Wait-Text "Network routes" 90
    }
    if (-not $el) {
        Report-LostTap "Routes (wait routes)"
        $null = Check "the routes page opens" ($false)
        $texts = @()
        try {
            $root = Get-UiRoot
            if ($root) {
                $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
                foreach ($e in $all) { if ($e.Current.Name) { $texts += $e.Current.Name } }
            }
        } catch { }
        Write-Host "INFO  instead of the routes page: $(($texts | Select-Object -Unique) -join ' | ')"
        Save-Picture "not-open" | Out-Null
        return $false
    }
    $script:currentPage = "routes"
    return $true
}

function Goto-Settings {
    if (-not (Tap-Name "Settings" 30)) { return $false }
    $ok = [bool](Wait-Text $SETTINGS_SUBTITLE 30)
    if ($ok) { $script:currentPage = "settings" }
    return $ok
}

function Back-To-Routes {
    for ($i = 0; $i -lt 3; $i++) {
        $null = Tap-Name "Routes" 10
        if (Wait-Text "Network routes" 10) { $script:currentPage = "routes"; return $true }
        Report-LostTap "Routes (back to routes)"
    }
    return $false
}

function No-Card([string]$When) {
    Close-WindowQuiet
    Open-Window $When | Out-Null
    $null = Wait-Routes
    $atOnce = Find-Text $CARD
    $null = Goto-Settings
    $null = Back-To-Routes
    $routes = Find-Text "Network routes"
    $cardNow = Find-Text $CARD
    $null = Check "no card $When" ((($null -eq $atOnce) -and ($null -ne $routes) -and ($null -eq $cardNow)))
    Close-Window $When
}

function Third-Opening {
    No-Card "at the first opening"
    No-Card "at the second opening"
    $ctl = Get-Asked
    $askedList = @()
    if ($ctl) { $askedList = @($ctl.asked) }
    $null = Check "nothing was sent to the mailing list so far" (($askedList.Count -eq 0)) ($askedList -join ',')
    Open-Bridge
    try {
        Start-RoutedProgram
        $snapNow = Tell "snapshot" @{ force = $true }
        $binding = @($snapNow.bindings | Where-Object { $_ -and $_.app -eq $app -and $_.iface -eq $network })[0]
        $bindingStatus = if ($binding) { $binding.status } else { "none" }
        $null = Check "the binding is routed" (($null -ne $binding) -and ($bindingStatus -eq "routed")) "status: $bindingStatus"
    } finally { Close-Bridge }
    Close-WindowQuiet
    Open-Window "the third opening" | Out-Null
    $null = Wait-Routes
    $null = Wait-Counted
    $uiNow = $null
    try { $uiNow = [System.IO.File]::ReadAllText("$env:LOCALAPPDATA\InterMux\ui.json") | ConvertFrom-Json } catch { }
    $null = Check "ui.json says opens 3 and routed" (($null -ne $uiNow) -and ($uiNow.opens -eq 3) -and ($uiNow.routed -eq $true)) "opens: $($uiNow.opens), routed: $($uiNow.routed)"
    if (-not (Find-Text $CARD)) {
        $null = Goto-Settings
        $null = Back-To-Routes
    }
    $card = Wait-Text $CARD 30
    if (-not $card) { Print-StateInfo "the card comes at the third opening" }
    $null = Check "the card comes at the third opening" (([bool]$card))
    $null = Check '"Subscribe"' (([bool](Wait-Text "Subscribe" 10)))
    $null = Check '"Maybe later"' (([bool](Wait-Text "Maybe later" 10)))
    $null = Check '"Don''t ask again"' (([bool](Wait-Text "Don't ask again" 10)))
    $ctl = Get-Asked
    $askedList = @()
    if ($ctl) { $askedList = @($ctl.asked) }
    $null = Check "only the list's settings were asked for ($($askedList -join ','))" ((($askedList.Count -eq 1) -and ($askedList[0] -eq "/v1/config")))
}

function Answer([string]$Words, [string]$PictureName) {
    $null = Tap-Name $Words 30
    $null = Check '"You can subscribe any time in Settings."' (([bool](Wait-Text $LATER 30)))
    $null = Check "the card goes after `"$Words`"" (($null -eq (Find-Text $CARD)))
    $expectedState = if ($Words -like "Maybe*") { "later" } else { "never" }
    $savedFirst = Wait-Until {
        try {
            $j = [System.IO.File]::ReadAllText("$env:LOCALAPPDATA\InterMux\newsletter.json") | ConvertFrom-Json
            $j.state -eq $expectedState
        } catch { $false }
    } 30
    $null = Check "the answer is saved before the window closes" $savedFirst
    $null = Wait-Counted
    $null = Save-Picture $PictureName
}

function Fresh-State {
    Close-WindowQuiet
    $dir = "$env:LOCALAPPDATA\InterMux"
    New-Item -ItemType Directory -Force $dir | Out-Null
    Remove-Item "$dir\ui.json", "$dir\newsletter.json", "$dir\newsletter-meta.json", "$dir\newsletter-intent.json", "$dir\updates.json" -Force -ErrorAction SilentlyContinue
    $script:openCount = 0
    # routed stays false until the window itself sees the working route (made by Make-RouteWork below).
    $seed = '{"opens":0,"routed":false,"page":"routes"}'
    [System.IO.File]::WriteAllText("$dir\ui.json", $seed, (New-Object System.Text.UTF8Encoding $false))
    $null = Post-Control "/__control/reset"
    Make-RouteWork
}

function Days-Past([double]$Days) {
    Close-WindowQuiet
    $path = "$env:LOCALAPPDATA\InterMux\newsletter.json"
    if (-not (Test-Path $path)) { $null = Check "the app has saved a date" ($false); return }
    $text = [System.IO.File]::ReadAllText($path)
    $matches = [System.Text.RegularExpressions.Regex]::Matches($text, '(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)((?:\.\d+)?Z)')
    if ($matches.Count -eq 0) { $null = Check "the app has saved a date" ($false); return }
    $new = $text
    for ($i = $matches.Count - 1; $i -ge 0; $i--) {
        $m = $matches[$i]
        $dt = [datetime]::Parse($m.Groups[1].Value, [System.Globalization.CultureInfo]::InvariantCulture)
        $replacement = $dt.AddDays(-$Days).ToString("yyyy-MM-ddTHH:mm:ss") + $m.Groups[2].Value
        $new = $new.Substring(0, $m.Index) + $replacement + $new.Substring($m.Index + $m.Length)
    }
    [System.IO.File]::WriteAllText($path, $new, (New-Object System.Text.UTF8Encoding $false))
}

function Set-Email([string]$Address) {
    $root = Get-UiRoot
    if (-not $root) { return $false }
    $cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit)
    $edits = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
    if ($edits.Count -eq 0) { return $false }
    $target = $null
    foreach ($e in $edits) { if ($e.Current.Name -like "*mail*") { $target = $e; break } }
    if (-not $target) { $target = $edits.Item(0) }
    try {
        $value = $null
        if ($target.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$value)) { $value.SetValue($Address); return $true }
    } catch { }
    $null = Invoke-Element $target
    try { [System.Windows.Forms.SendKeys]::SendWait($Address); return $true } catch { return $false }
}

function Subscribe-Flow([string]$PicturePrefix) {
    $null = Wait-Text "Email" 30
    # The button works once the window has drawn the address; a person waits for that without noticing.
    $button = $null
    foreach ($try in 1..3) {
        $null = Set-Email $EMAIL
        $end = (Get-Date).AddSeconds(5)
        while (-not $button -and (Get-Date) -lt $end) {
            $buttons = @(Find-Clickable "Subscribe")
            if ($buttons.Count -gt 0) { $button = $buttons[$buttons.Count - 1] } else { Start-Sleep -Milliseconds 100 }
        }
        if ($button) { break }
        Write-Host "INFO  the address was not taken, try $try"
        $script:lostTaps++
    }
    $null = Save-Picture "$PicturePrefix-form"
    $null = Check '"Subscribe" can be pressed' (([bool]$button))
    if ($button) { $null = Invoke-Element $button }
    $null = Check "`"Almost done. Confirm with the link we sent to $EMAIL.`"" (([bool](Wait-Text "Almost done. Confirm with the link we sent to $EMAIL." 60)))
    $null = Check "the almost-done line is found by prefix" ((@(Find-Prefix "Almost done.")).Count -ge 1)
    $ctl = Get-Asked
    $sent = @{}
    if ($ctl -and $ctl.sign_up) {
        foreach ($p in $ctl.sign_up.PSObject.Properties) { if ($p.Name -ne "install_id") { $sent[$p.Name] = $p.Value } }
    }
    $expected = @{ email = $EMAIL; platform = "windows"; version = "3.0.0"; build_channel = "stable" }
    $match = ($sent.Count -eq $expected.Count)
    if ($match) { foreach ($k in $expected.Keys) { if ($sent[$k] -ne $expected[$k]) { $match = $false } } }
    $sentText = ($sent | ConvertTo-Json -Compress)
    $null = Check "the sign-up says no more than address, system and version, and is a stable one ($sentText)" ($match)
    $null = Check "3.0.0 signs up as stable" ((($ctl -and $ctl.sign_up -and $ctl.sign_up.build_channel -eq "stable")))
}

function Later-Twice {
    Fresh-State
    Third-Opening
    $null = Save-Picture "later-1-card"
    Answer "Maybe later" "later-2-later"
    No-Card "at the next opening"
    Days-Past 2
    No-Card "after 2 days"
    Days-Past 1.05
    Close-WindowQuiet
    Open-Window "after 3 days" | Out-Null
    $null = Wait-Routes
    $cardBack = Wait-Text $CARD 30
    if (-not $cardBack) { Print-StateInfo "the card comes back after 3 days" }
    $null = Check "the card comes back after 3 days" (([bool]$cardBack))
    $null = Save-Picture "later-3-card-again"
    Answer "Maybe later" "later-4-later-again"
    No-Card "at the opening after the reminder"
    Days-Past 4
    No-Card "4 days after the reminder"
    Days-Past 60
    No-Card "two months after the reminder"
}

function Never-Again {
    Fresh-State
    Third-Opening
    Answer "Don't ask again" "never-1-never"
    Days-Past 4
    No-Card "after 4 days"
    Days-Past 60
    No-Card "after two months"
}

function Settings-Story {
    Fresh-State
    Close-WindowQuiet
    Open-Window "in Settings" | Out-Null
    $null = Goto-Settings
    $null = Scroll-To "News by email"
    $null = Check '"News by email"' (([bool](Wait-Text "News by email" 10)))
    $null = Check '"Off"' (([bool](Wait-RowBadge "News by email" "Off" 10)))
    $null = Save-Picture "settings-1-settings"
    $null = Scroll-To "Check for updates when InterMux opens"
    $null = Check '"Check for updates when InterMux opens"' (([bool](Wait-Text "Check for updates when InterMux opens" 10)))
    $null = Save-Picture "settings-updates"
    $null = Scroll-To "News by email"
    Subscribe-Flow "settings"
    $null = Scroll-To "Confirm by email"
    $null = Check '"Confirm by email"' (([bool](Wait-Text "Confirm by email" 10)))
    $null = Post-Control "/__control/confirm"
    $null = Check "the confirmation shows by itself" (([bool](Wait-Text "You're subscribed to InterMux news." 60)))
    $almost = @(Find-Prefix "Almost done.")
    $null = Check "nothing still asks to confirm" (($almost.Count -eq 0))
    $null = Scroll-To "Unsubscribe"
    $null = Check '"On"' (([bool](Wait-RowBadge "News by email" "On" 10)))
    $null = Save-Picture "settings-2-subscribed"
    $null = Tap-Name "Unsubscribe" 30
    $null = Check '"Unsubscribe?"' (([bool](Wait-Text "Unsubscribe?" 30)))
    $over = @(Find-Clickable "Unsubscribe")
    $button = $null
    if ($over.Count -gt 0) { $button = $over[$over.Count - 1] }
    if (Check "the question can be answered" (([bool]$button))) { $null = Invoke-Element $button }
    $null = Check '"You''re unsubscribed."' (([bool](Wait-Text "You're unsubscribed." 60)))
    $ctl = Get-Asked
    $null = Check "the mailing list knows" ((($ctl -ne $null) -and ($ctl.state -eq "unsubscribed")))
    $null = Scroll-To "News by email"
    $null = Check '"Off"' (([bool](Wait-RowBadge "News by email" "Off" 10)))
    $null = Save-Picture "settings-3-unsubscribed"
    Close-Window "after unsubscribing"
    No-Card "at the second opening"
    No-Card "at the third opening"
    Days-Past 4
    No-Card "after 4 days"
    Days-Past 60
    No-Card "after two months"
}

function From-Card {
    Fresh-State
    Third-Opening
    Subscribe-Flow "from-card"
    $null = Check "the card goes after the sign-up" (($null -eq (Find-Text $CARD)))
    $null = Save-Picture "from-card-after"
    Close-Window "after the sign-up"
    No-Card "at the next opening"
    Days-Past 4
    No-Card "after 4 days"
}

# The sign-up in Settings and its answer once more, at a machine's pace.
function Quick-SignUp([int]$n) {
    Fresh-State
    Close-WindowQuiet
    Open-Window "for sign-up $n" | Out-Null
    $null = Goto-Settings
    $null = Scroll-To "News by email"
    Subscribe-Flow "again-$n"
    $null = Post-Control "/__control/confirm"
    $null = Check "sign-up ${n}: the confirmation shows by itself" (([bool](Wait-Text "You're subscribed to InterMux news." 60)))
    Close-Window "after sign-up $n"
}

# A stuck window or a missing part ends its own story; the next one starts afresh.
function Story([scriptblock]$Steps) {
    try { & $Steps } catch {
        $null = Check "the story ran to its end" ($false) "$_"
        try { Close-WindowQuiet } catch { $script:window = $null }
        try { Close-Bridge } catch { $script:bridge = $null }
    }
}

# ---- main ----

$script:installedExe = "$env:ProgramFiles\InterMux\InterMux.exe"
$exitCode = 0
try {
    $Exe = (Resolve-Path $Exe).Path
    $Fakenet = (Resolve-Path $Fakenet).Path
    $resolvedPictures = (Resolve-Path $Pictures -ErrorAction SilentlyContinue).Path
    if ($resolvedPictures) { $Pictures = $resolvedPictures }
    else { New-Item -ItemType Directory -Force $Pictures | Out-Null; $Pictures = (Resolve-Path $Pictures).Path }
    New-Item -ItemType Directory -Force $Work, "$Work\out", $script:appdata | Out-Null
    $env:LOCALAPPDATA = $script:appdata
    $env:INTERMUX_NEWSLETTER_URL = "http://127.0.0.1:$Port/p/intermux"

    Start-Standin

    $setup = Start-Process -FilePath $Exe -ArgumentList "--setup" -Wait -PassThru -RedirectStandardOutput "$Work\setup.out" -RedirectStandardError "$Work\setup.err"
    if ($setup.ExitCode -ne 0) { throw "InterMux.exe --setup ended with $($setup.ExitCode): $(Get-Content "$Work\setup.out", "$Work\setup.err" -ErrorAction SilentlyContinue)" }
    if (-not (Test-Path $script:installedExe)) { throw "the setup did not install InterMux.exe" }

    $net = Start-Process -FilePath $Fakenet -PassThru -WindowStyle Hidden -ArgumentList "serve", "`"$network`"", "network-b", "10.77.1.2" `
        -RedirectStandardOutput "$Work\net.out" -RedirectStandardError "$Work\net.err"
    $script:started["net"] = $net.Id
    if (-not (Wait-Until { (Get-Content "$Work\net.out" -ErrorAction SilentlyContinue) -contains "ready" } 30)) {
        throw "the test network did not start: $(Get-Content "$Work\net.err" -ErrorAction SilentlyContinue)"
    }

    Copy-Item "$env:SystemRoot\System32\curl.exe" $app -Force
    New-Entry

    Story { Later-Twice }
    Story { Never-Again }
    Story { Settings-Story }
    Story { From-Card }
    foreach ($n in 1..$SignUps) { Story { Quick-SignUp $n } }
} catch {
    $null = Check "the test ran to the end" ($false) "$_"
} finally {
    Close-WindowQuiet
    if ($script:bridge) { Close-Bridge }
    foreach ($role in @("net", "server")) {
        $id = $script:started[$role]
        if ($id) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
    }
    Write-Host "INFO  lost taps: $script:lostTaps, stuck windows: $script:hangs"
    if ($script:report.Count -lt $script:minChecks) {
        [void]$script:report.Add("- **MISSING**: the expected number of checks ran ($($script:report.Count) of at least $script:minChecks)")
        $script:failed++
    }
    $total = $script:report.Count
    $bad = $script:failed
    $text = "# Newsletter offer: $($total - $bad) of $total as expected`n`n" + ($script:report -join "`n") + "`n"
    try { [System.IO.File]::WriteAllText("$Pictures\report.md", $text, (New-Object System.Text.UTF8Encoding $false)) } catch { Write-Host "INFO  could not write the report: $_" }
    if ($bad -gt 0) { $exitCode = 1; Write-Host "NEWSLETTER WINDOW: failed ($bad checks)" } else { Write-Host "NEWSLETTER WINDOW: ok" }
}
exit $exitCode
