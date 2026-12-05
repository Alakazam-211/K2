# install-smoke.ps1: install a signed K2 Windows setup silently on the build box, check
# every program it put down with Windows' own verifier, and uninstall it. This is the
# only place the installed uninstall.exe can be checked. The box could lie here, so it
# is a regression check, not a trust check; the signer's own checks are the control.
#
#   install-smoke.ps1 -Setup <setup.exe> -PublisherB64 <base64 of the UTF-8 name> [-Dir <dir>]
#   install-smoke.ps1 -CheckOnly <dir> -PublisherB64 <...>      checks only (the test uses this)
#
# The hooks it runs stop every k2.exe, k2-daemon.exe and frpc.exe on the box, not only
# the ones it installed. Nothing else on the box can rely on those during a release.
#
# Prints SMOKE_OK at the end. Any file that isn't Valid and signed by the publisher is
# named, and it exits 1. -AllowUntrustedRoot accepts a chain that ends in a root this
# machine doesn't trust (the throwaway certificate in the W0 spike and the fixtures).
# A file that isn't signed, or whose bytes changed, always fails.
param(
    [string]$Setup,
    [string]$CheckOnly,
    [Parameter(Mandatory = $true)][string]$PublisherB64,
    [string]$Dir = 'D:\k2-smoke\K2',
    [switch]$AllowUntrustedRoot
)
$ErrorActionPreference = 'Stop'
$Publisher = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($PublisherB64))

function Get-SubjectO([System.Security.Cryptography.X509Certificates.X509Certificate2]$Cert) {
    # X500DistinguishedName: one attribute per line, values never escaped this way.
    $text = $Cert.SubjectName.Decode([System.Security.Cryptography.X509Certificates.X500DistinguishedNameFlags]::UseNewLines)
    $values = @($text -split "`r?`n" | Where-Object { $_ -like 'O=*' } | ForEach-Object { $_.Substring(2).Trim('"') })
    if ($values.Count -ne 1) { return $null }
    return $values[0]
}

function Test-Tree([string]$Root) {
    $files = @(Get-ChildItem -LiteralPath $Root -Recurse -File | Where-Object { $_.Extension -match '^\.(exe|dll)$' })
    if ($files.Count -eq 0) { Write-Output "FATAL: no programs under $Root"; return 1 }
    $bad = 0
    foreach ($f in $files) {
        $sig = Get-AuthenticodeSignature -LiteralPath $f.FullName
        $status = [string]$sig.Status
        $ok = ($status -eq 'Valid') -or ($AllowUntrustedRoot -and $status -eq 'UnknownError' -and $sig.StatusMessage -match 'trusted root|root certificate')
        $subject = if ($sig.SignerCertificate) { Get-SubjectO $sig.SignerCertificate } else { $null }
        if (-not $ok) {
            Write-Output "FAIL $($f.FullName): $status ($($sig.StatusMessage))"
            $bad++
        } elseif ($subject -cne $Publisher) {
            Write-Output "FAIL $($f.FullName): signed by O=$subject, expected O=$Publisher"
            $bad++
        } else {
            $stamp = if ($sig.TimeStamperCertificate) { 'timestamped' } else { 'no timestamp' }
            Write-Output "ok   $($f.Name): O=$subject, $status, $stamp"
        }
    }
    Write-Output "$($files.Count) programs checked, $bad failed"
    return $bad
}

if ($CheckOnly) {
    $r = Test-Tree $CheckOnly
    $r | Where-Object { $_ -is [string] } | Write-Output
    $n = @($r | Where-Object { $_ -isnot [string] })[-1]
    if ($n -ne 0) { exit 1 }
    Write-Output 'SMOKE_OK'
    exit 0
}

if (-not $Setup -or -not (Test-Path -LiteralPath $Setup)) { Write-Output "FATAL: no setup at $Setup"; exit 1 }
if (Test-Path -LiteralPath $Dir) { Remove-Item -LiteralPath $Dir -Recurse -Force }

# The hooks stop a running K2 before they overwrite it: a stand-in named frpc.exe must
# be gone after the install, and another after the uninstall.
function Start-StandIn {
    $d = Join-Path $env:TEMP "k2-smoke-standin-$PID"
    New-Item -ItemType Directory -Force -Path $d | Out-Null
    $exe = Join-Path $d 'frpc.exe'
    Copy-Item -Force (Join-Path $env:WINDIR 'System32\PING.EXE') $exe
    return Start-Process -FilePath $exe -ArgumentList '-n', '600', '127.0.0.1' -WindowStyle Hidden -PassThru
}
function Assert-Gone($Proc, [string]$When) {
    for ($i = 0; $i -lt 20 -and -not $Proc.HasExited; $i++) { Start-Sleep -Milliseconds 500 }
    if (-not $Proc.HasExited) {
        Write-Output "FAIL the hook did not stop a running frpc.exe $When"
        $Proc.Kill()
        return 1
    }
    Write-Output "ok   the hook stopped a running frpc.exe $When"
    return 0
}

$standIn = Start-StandIn
$p = Start-Process -FilePath $Setup -ArgumentList '/S', "/D=$Dir" -Wait -PassThru
if ($p.ExitCode -ne 0) { Write-Output "FATAL: the silent install exited $($p.ExitCode)"; exit 1 }
$hookBad = Assert-Gone $standIn 'on install'
$uninstall = Join-Path $Dir 'uninstall.exe'
if (-not (Test-Path -LiteralPath $uninstall)) { Write-Output "FATAL: no uninstall.exe at $uninstall"; exit 1 }

$r = Test-Tree $Dir
$r | Where-Object { $_ -is [string] } | Write-Output
$n = @($r | Where-Object { $_ -isnot [string] })[-1]

# Uninstall either way, so a failed check doesn't leave an install behind.
$standIn = Start-StandIn
$u = Start-Process -FilePath $uninstall -ArgumentList '/S' -Wait -PassThru
if ($u.ExitCode -ne 0) { Write-Output "FATAL: the silent uninstall exited $($u.ExitCode)"; exit 1 }
# The uninstaller re-runs itself from TEMP and returns early; give it a moment.
# The app's program: k5-app.exe in a K5 setup (its mainBinaryName), k2.exe in K2's.
$app = if ([IO.Path]::GetFileName($Setup) -like 'K5_*') { 'k5-app.exe' } else { 'k2.exe' }
for ($i = 0; $i -lt 60 -and (Test-Path -LiteralPath (Join-Path $Dir $app)); $i++) { Start-Sleep -Seconds 1 }
if (Test-Path -LiteralPath (Join-Path $Dir $app)) { Write-Output "FATAL: $app is still there after the uninstall"; exit 1 }
$hookBad2 = Assert-Gone $standIn 'on uninstall'
Remove-Item -LiteralPath (Join-Path $env:TEMP "k2-smoke-standin-$PID") -Recurse -Force -ErrorAction SilentlyContinue

Write-Output @($hookBad | Where-Object { $_ -is [string] })
Write-Output @($hookBad2 | Where-Object { $_ -is [string] })
if ($n -ne 0 -or @($hookBad)[-1] -ne 0 -or @($hookBad2)[-1] -ne 0) { exit 1 }
Write-Output 'SMOKE_OK'
exit 0
