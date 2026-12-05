# K5's takeover lane (0.47.0) on Windows: the compile check and the lane's
# Windows tests, for the one Windows builder on K2-WIN-AX41. One command,
# from a clean checkout of the branch at the sha under check:
#
#   pwsh -NoProfile -File scripts/ci/takeover-windows-check.ps1
#
# What it covers (Rosson 12-05's Windows half, never built off Windows):
# - cargo check of the desktop app (k2, src-tauri), k2-client and k2-daemon,
#   lib + tests, for x86_64-pc-windows-msvc, under brand k5 and brand k2:
#   vault::windows_presence (Hello, then the Windows password prompt when
#   Hello isn't set up or its prompt is closed), k5_bridge::person (now in
#   every brand), K2's --k5-person-check and --k5-move-back modes, and the
#   app's takeover stand-ins (k5_takeover_off: the takeover engine itself is
#   macOS/Linux only, so Windows has no takeover tests to run).
# - the lane's tests that run on Windows: k2-client's k5_bridge (the
#   Hello-or-password rule, Move back's Windows tests, the person checks)
#   and k2-daemon's k5_ and vault::windows tests.
#
# No real prompt is shown (the tests use fakes); nothing touches this PC's
# K2 home, keychain or daemon: every test makes its own temp folders. The
# frontend and frpc are stubbed when absent: this checks Rust, it makes no
# bundle. Exit 0 only when every step passed; each step prints its exit code.
$ErrorActionPreference = "Stop"
Set-Location (Resolve-Path (Join-Path $PSScriptRoot "..\.."))
$target = "x86_64-pc-windows-msvc"
$env:CARGO_PROFILE_DEV_DEBUG = "0"
$env:CARGO_PROFILE_TEST_DEBUG = "0"
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "4" }

New-Item -ItemType Directory -Force -Path "out\renderer", "src-tauri\binaries", "src-tauri\dfn3" | Out-Null
if (-not (Test-Path "out\renderer\index.html")) { Set-Content -Path "out\renderer\index.html" -Value "<!doctype html><title>stub</title>" }
$frpc = "src-tauri\binaries\frpc-$target.exe"
if (-not (Test-Path $frpc)) { New-Item -ItemType File -Path $frpc | Out-Null }
if (-not (Get-ChildItem "src-tauri\dfn3" -File -ErrorAction SilentlyContinue)) { Set-Content -Path "src-tauri\dfn3\stub.txt" -Value "stub" }

$failed = @()
function Step([string]$name, [string[]]$cargoArgs) {
    # cargo writes its progress to stderr: never a terminating error here;
    # its exit code decides.
    $ErrorActionPreference = "Continue"
    Write-Host "== $name"
    & cargo @cargoArgs 2>&1 | Tee-Object -FilePath "takeover-windows-check.log" -Append | Select-String -Pattern "^(error|warning: unused)|^test result|FAILED|panicked" | ForEach-Object { Write-Host $_.Line }
    $code = $LASTEXITCODE
    Write-Host "   exit $code"
    if ($code -ne 0) { $script:failed += $name }
}

Remove-Item -ErrorAction SilentlyContinue "takeover-windows-check.log"
foreach ($brand in @("k5", "k2")) {
    $env:K2_BRAND_DIR = (Resolve-Path "brand\$brand").Path
    # k5-cli too: the K5 setup ships it (k5-cli.exe, the k5 command), so it must build on Windows.
    Step "brand ${brand}: cargo check (k2, k2-client, k2-daemon, k5-cli; lib + tests)" @("check", "--locked", "--target", $target, "-p", "k2", "-p", "k2-client", "-p", "k2-daemon", "-p", "k5-cli", "--lib", "--tests")
    Step "brand ${brand}: k2-client k5_bridge tests" @("test", "--locked", "--target", $target, "-p", "k2-client", "--lib", "--", "k5_bridge")
    Step "brand ${brand}: k2-daemon k5_ and vault::windows tests" @("test", "--locked", "--target", $target, "-p", "k2-daemon", "--lib", "--", "k5_", "vault::windows")
}

if ($failed.Count -gt 0) {
    Write-Host "takeover-windows-check: FAILED: $($failed -join '; ') (full output: takeover-windows-check.log)"
    exit 1
}
Write-Host "takeover-windows-check: OK (brands k5 and k2)"
exit 0
