<#
.SYNOPSIS
Sends one `ping` to the InterMux engine pipe and prints the reply; exits 1 unless it says ok.
#>
$ErrorActionPreference = "Stop"
# FILE_GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES: the pipe refuses GENERIC_WRITE.
$rights = [System.IO.Pipes.PipeAccessRights]0x0012018B
$pipe = New-Object System.IO.Pipes.NamedPipeClientStream(
    ".", "ProtectedPrefix\Administrators\InterMux\engine", $rights,
    [System.IO.Pipes.PipeOptions]::None,
    [System.Security.Principal.TokenImpersonationLevel]::Identification,
    [System.IO.HandleInheritability]::None)
try {
    $pipe.Connect(5000)
    Add-Type -AssemblyName System.IO.Pipes.AccessControl -ErrorAction SilentlyContinue
    # The window looks at the owner too, before it sends anything.
    $acl = [System.IO.Pipes.PipesAclExtensions]::GetAccessControl($pipe)
    $owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
    if ($owner -notin "S-1-5-18", "S-1-5-32-544") { throw "the pipe belongs to $owner" }
    $bytes = [System.Text.Encoding]::UTF8.GetBytes('{"v":1,"action":"ping","params":{}}' + "`n")
    $pipe.Write($bytes, 0, $bytes.Length)
    $pipe.Flush()
    $reader = New-Object System.IO.StreamReader($pipe, [System.Text.Encoding]::UTF8)
    $reply = $reader.ReadLine()
} finally {
    $pipe.Dispose()
}
Write-Host $reply
if ($reply -notmatch '"ok"\s*:\s*true') { exit 1 }
