# windows-install-smoke.ps1: test 12 of prd-windows-authenticode-and-omarchy-listing-v1,
# on the Windows box. scripts/windows/install-smoke.ps1 -CheckOnly must pass a folder
# of files signed by the publisher, and fail a doctored one, naming the file.
#
#   windows-install-smoke.ps1 -Smoke <install-smoke.ps1> -Signed <file signed by the publisher>
#       -Unsigned <unsigned exe> -PublisherB64 <base64> [-AllowUntrustedRoot]
#
# -AllowUntrustedRoot when -Signed comes from a throwaway certificate.
param(
    [Parameter(Mandatory = $true)][string]$Smoke,
    [Parameter(Mandatory = $true)][string]$Signed,
    [Parameter(Mandatory = $true)][string]$Unsigned,
    [Parameter(Mandatory = $true)][string]$PublisherB64,
    [switch]$AllowUntrustedRoot
)
$ErrorActionPreference = 'Stop'
$script:pass = 0
$script:fail = 0
function Pass([string]$m) { Write-Output "  ok: $m"; $script:pass++ }
function Fail([string]$m, [string]$d) { Write-Output "  FAIL: $m"; Write-Output "        $d"; $script:fail++ }

$root = Join-Path $env:TEMP "k2-smoke-test-$PID"
function Reset-Dir { if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }; New-Item -ItemType Directory -Path $root | Out-Null }
function Run-Check([string]$Publisher64) {
    $args2 = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $Smoke, '-CheckOnly', $root, '-PublisherB64', $Publisher64)
    if ($AllowUntrustedRoot) { $args2 += '-AllowUntrustedRoot' }
    $script:out = (& powershell @args2 2>&1 | Out-String)
    return $LASTEXITCODE
}

Reset-Dir
Copy-Item -LiteralPath $Signed -Destination (Join-Path $root 'k2.exe')
$rc = Run-Check $PublisherB64
if ($rc -eq 0 -and $script:out -match 'SMOKE_OK') { Pass 'a folder of signed files passes' } else { Fail 'signed folder' "exit ${rc}: $($script:out)" }

Copy-Item -LiteralPath $Unsigned -Destination (Join-Path $root 'k2-daemon.exe')
$rc = Run-Check $PublisherB64
if ($rc -eq 1 -and $script:out -match 'FAIL .*k2-daemon\.exe: NotSigned' -and $script:out -notmatch 'SMOKE_OK') { Pass 'a doctored unsigned file fails, and its path is named' } else { Fail 'unsigned file' "exit ${rc}: $($script:out)" }

Reset-Dir
$bytes = [IO.File]::ReadAllBytes($Signed)
$bytes[0x400] = $bytes[0x400] -bxor 0xFF
[IO.File]::WriteAllBytes((Join-Path $root 'k2.exe'), $bytes)
$rc = Run-Check $PublisherB64
if ($rc -eq 1 -and $script:out -match 'FAIL .*k2\.exe: HashMismatch') { Pass 'one changed byte fails as HashMismatch' } else { Fail 'tampered file' "exit ${rc}: $($script:out)" }

Reset-Dir
Copy-Item -LiteralPath $Signed -Destination (Join-Path $root 'k2.exe')
$other = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('Someone Else, Inc.'))
$rc = Run-Check $other
if ($rc -eq 1 -and $script:out -match 'expected O=Someone Else, Inc\.') { Pass 'another publisher name fails' } else { Fail 'wrong publisher' "exit ${rc}: $($script:out)" }

Reset-Dir
$rc = Run-Check $PublisherB64
if ($rc -eq 1 -and $script:out -match 'no programs under') { Pass 'an empty folder fails' } else { Fail 'empty folder' "exit ${rc}: $($script:out)" }

Remove-Item -LiteralPath $root -Recurse -Force
Write-Output "windows-install-smoke: $($script:pass) passed, $($script:fail) failed"
if ($script:fail -ne 0) { exit 1 }
exit 0
