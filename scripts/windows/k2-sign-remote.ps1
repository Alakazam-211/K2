# k2-sign-remote.ps1: Tauri's bundle.windows.signCommand on the Windows build box,
# set only by build-nsis-release.ps1 -Sign. No signing key lives on this box.
#
# For each file Tauri or makensis wants signed:
#   1. copy it to <Root>\outbox\<id>__<name>.req (through a .part, so a half-written
#      file is never seen);
#   2. wait for the release Mac, which already drives this build over ssh, to fetch
#      it, sign it, and put back <Root>\inbox\<id>.signed or <id>.refused
#      (scripts/lib/windows-sign-broker.sh). The box never connects to the Mac;
#   3. check the answer is a PE with a signature, replace the file, exit 0.
#
# Anything else exits 1, and Tauri stops the build: a refusal, or no answer in time.
param(
    [Parameter(Mandatory = $true, Position = 0)][string]$File,
    [string]$Root = 'D:\k2sign',
    # How long one file may wait. In a release nothing is signed until the pre-flight gates
    # pass (K2_WIN_SIGN_HOLD), and on a busy evening they took 43 minutes (0.46.21); a build
    # that gives up here has used one of the version's two. A refusal comes back at once, and
    # an aborted release stops this box's build itself, so waiting long costs nothing.
    [int]$TimeoutSec = 3600
)
$ErrorActionPreference = 'Stop'

function Log([string]$msg) {
    $line = '{0} {1}' -f (Get-Date -Format o), $msg
    # Several signers may log at once only if Tauri ever goes parallel; retry a sharing clash.
    for ($i = 0; $i -lt 20; $i++) {
        try { Add-Content -LiteralPath (Join-Path $Root 'sign.log') -Value $line; return } catch { Start-Sleep -Milliseconds 100 }
    }
}

function Fail([string]$msg) {
    Log "FAIL $File : $msg"
    [Console]::Error.WriteLine("k2-sign-remote: $msg")
    exit 1
}

# True when the file is a PE whose security directory holds something.
function Test-PeSigned([string]$Path) {
    $b = [IO.File]::ReadAllBytes($Path)
    if ($b.Length -lt 512 -or $b[0] -ne 0x4D -or $b[1] -ne 0x5A) { return $false }
    $pe = [BitConverter]::ToInt32($b, 0x3C)
    if ($pe -lt 0 -or $pe + 24 -ge $b.Length -or [BitConverter]::ToUInt32($b, $pe) -ne 0x00004550) { return $false }
    $magic = [BitConverter]::ToUInt16($b, $pe + 24)
    if ($magic -eq 0x10B) { $dir = $pe + 24 + 128 } elseif ($magic -eq 0x20B) { $dir = $pe + 24 + 144 } else { return $false }
    if ($dir + 8 -gt $b.Length) { return $false }
    $size = [BitConverter]::ToUInt32($b, $dir + 4)
    return ($size -gt 0)
}

if (-not (Test-Path -LiteralPath $File)) { Fail "no such file: $File" }
$full = (Resolve-Path -LiteralPath $File).Path
$name = [IO.Path]::GetFileName($full)
$outbox = Join-Path $Root 'outbox'
$inbox = Join-Path $Root 'inbox'
if (-not (Test-Path -LiteralPath $outbox) -or -not (Test-Path -LiteralPath $inbox)) {
    Fail "$Root has no outbox and inbox: run this through build-nsis-release.ps1 -Sign"
}

$id = [DateTime]::UtcNow.Ticks.ToString() + '-' + $PID
$size = (Get-Item -LiteralPath $full).Length
Log "REQUEST id=$id name=$name size=$size path=$full"
Write-Output "k2-sign-remote: asking the release Mac to sign $name ($size bytes, id $id)"

$part = Join-Path $outbox "$id.part"
Copy-Item -LiteralPath $full -Destination $part -Force
Rename-Item -LiteralPath $part -NewName "${id}__$name.req"

$signed = Join-Path $inbox "$id.signed"
$refused = Join-Path $inbox "$id.refused"
$deadline = (Get-Date).AddSeconds($TimeoutSec)
while ($true) {
    if (Test-Path -LiteralPath $refused) {
        $why = (Get-Content -LiteralPath $refused -Raw)
        Remove-Item -LiteralPath $refused -Force
        Fail "the release Mac refused ${name}: $why"
    }
    if (Test-Path -LiteralPath $signed) { break }
    if ((Get-Date) -ge $deadline) { Fail "no answer for $name after $TimeoutSec s (is the signing broker running on the release Mac?)" }
    Start-Sleep -Milliseconds 500
}

if (-not (Test-PeSigned $signed)) {
    Remove-Item -LiteralPath $signed -Force
    Fail "the answer for $name is not a signed PE"
}
Copy-Item -LiteralPath $signed -Destination $full -Force
Remove-Item -LiteralPath $signed -Force
Log "SIGNED id=$id name=$name"
Write-Output "k2-sign-remote: $name signed"
exit 0
