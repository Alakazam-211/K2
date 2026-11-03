# windows-prepare-pid.ps1: on the Windows box, build-nsis-release.ps1 -Prepare stops an
# earlier build and nothing else, and empties the signing folders. Uses its own temp
# folder and stand-in processes; it doesn't touch a real build's files.
#
#   windows-prepare-pid.ps1 -Script <path to build-nsis-release.ps1>
param([Parameter(Mandatory = $true)][string]$Script)
$ErrorActionPreference = 'Stop'
$script:pass = 0
$script:fail = 0
function Pass([string]$m) { Write-Output "  ok: $m"; $script:pass++ }
function Fail([string]$m, [string]$d) { Write-Output "  FAIL: $m"; Write-Output "        $d"; $script:fail++ }

$root = Join-Path $env:TEMP "k2-prepare-test-$PID"
New-Item -ItemType Directory -Force -Path $root | Out-Null
$pidFile = Join-Path $root 'k2-nsis-build.pid'
$sign = Join-Path $root 'sign'
# A stand-in for an earlier build: the same script name, so the command line matches.
$fakeDir = Join-Path $root 'fake'
New-Item -ItemType Directory -Force -Path $fakeDir | Out-Null
$fake = Join-Path $fakeDir 'build-nsis-release.ps1'
[IO.File]::WriteAllText($fake, 'Start-Sleep -Seconds 300')

function Ticks($id) { (Get-CimInstance Win32_Process -Filter "ProcessId = $id").CreationDate.ToUniversalTime().Ticks }
function Start-Fake { Start-Process -FilePath powershell -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $fake -WindowStyle Hidden -PassThru }
function Prepare {
    $script:out = (& powershell -NoProfile -ExecutionPolicy Bypass -File $Script -Version 0.0.0 -Tree $root -Target $root -Temp $root -SignRoot $sign -Prepare 2>&1 | Out-String)
    return $LASTEXITCODE
}
function Alive($p) { Start-Sleep -Milliseconds 700; return (Get-Process -Id $p.Id -ErrorAction SilentlyContinue) -ne $null }

# The folders.
New-Item -ItemType Directory -Force -Path (Join-Path $sign 'outbox'), (Join-Path $sign 'inbox') | Out-Null
[IO.File]::WriteAllText((Join-Path $sign 'outbox\1-1__k2.exe.req'), 'stale')
[IO.File]::WriteAllText((Join-Path $sign 'inbox\1-1.signed'), 'stale')
[IO.File]::WriteAllText((Join-Path $sign 'sign.log'), 'old')
$rc = Prepare
if ($rc -eq 0 -and $script:out -match 'PREPARED') { Pass 'prepare with no earlier build: exit 0' } else { Fail 'prepare' "exit ${rc}: $($script:out)" }
$left = @(Get-ChildItem -Recurse -File -LiteralPath $sign)
if ($left.Count -eq 0 -and (Test-Path (Join-Path $sign 'outbox')) -and (Test-Path (Join-Path $sign 'inbox'))) { Pass 'stale requests, answers and the old log are gone; both folders exist' } else { Fail 'folders' ($left | Out-String) }

# A pid Windows has reused for something else.
$other = Start-Process -FilePath (Join-Path $env:WINDIR 'System32\PING.EXE') -ArgumentList '-n', '300', '127.0.0.1' -WindowStyle Hidden -PassThru
[IO.File]::WriteAllText($pidFile, "$($other.Id) $(Ticks $other.Id)")
$rc = Prepare
if ((Alive $other) -and $script:out -notmatch 'stopping an earlier') { Pass 'a reused pid running something else is left alone' } else { Fail 'reused pid' "$($script:out)" }
if (-not (Test-Path -LiteralPath $pidFile)) { Pass 'and the pid file is gone' } else { Fail 'pid file left' '' }
Stop-Process -Id $other.Id -Force

# The same script name, but a process that started at another time.
$f1 = Start-Fake
[IO.File]::WriteAllText($pidFile, "$($f1.Id) 12345")
$rc = Prepare
if (Alive $f1) { Pass 'the right command line with the wrong start time is left alone' } else { Fail 'wrong start time' "$($script:out)" }
Stop-Process -Id $f1.Id -Force

# The real thing.
$f2 = Start-Fake
Start-Sleep -Milliseconds 700
[IO.File]::WriteAllText($pidFile, "$($f2.Id) $(Ticks $f2.Id)")
$rc = Prepare
if ($rc -eq 0 -and -not (Alive $f2) -and $script:out -match 'stopping an earlier build') { Pass 'a real earlier build is stopped' } else { Fail 'earlier build' "exit ${rc}: $($script:out)" }

# Garbage in the file.
[IO.File]::WriteAllText($pidFile, 'not a pid file')
$rc = Prepare
if ($rc -eq 0) { Pass 'a garbled pid file is ignored' } else { Fail 'garbled pid file' "exit ${rc}: $($script:out)" }

Remove-Item -LiteralPath $root -Recurse -Force
Write-Output "windows-prepare-pid: $($script:pass) passed, $($script:fail) failed"
if ($script:fail -ne 0) { exit 1 }
exit 0
