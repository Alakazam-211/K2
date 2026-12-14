# stage.ps1: the k5 brand's extra step in scripts/windows/build-nsis-release.ps1
# (-Brand k5 only; a k2-brand build never runs it). Builds the k5 command's
# program and stages it as a Tauri externalBin, installed as
# $INSTDIR\k5-cli.exe; the app's CLI install copies it into bin\ as k5.exe
# with k2.exe a hard link (k2_client::win_cli::point_commands). Unsigned
# here, like every Windows program until the Authenticode step (sign-off).
param(
    [Parameter(Mandatory = $true)][string]$Target,
    [Parameter(Mandatory = $true)][string]$Bin,
    [Parameter(Mandatory = $true)][string]$Triple,
    [Parameter(Mandatory = $true)][string]$Version,
    [int]$Jobs = 0
)
$ErrorActionPreference = 'Continue'
# R1 (A-V3): build k5-cli in its own CARGO_TARGET_DIR under $Target so it can
# run concurrently with the daemon+workers build without Cargo lock contention
# or rustls/ring feature unification.
$k5Target = Join-Path $Target 'k5-cli'
$env:CARGO_TARGET_DIR = $k5Target
if ($Jobs -gt 0) { $env:CARGO_BUILD_JOBS = "$Jobs" }
Write-Output "=== cargo build k5-cli ($(Get-Date -Format T)) target=$k5Target brand=$env:K2_BRAND_DIR"
cargo build --release -p k5-cli --bin k5-cli
if ($LASTEXITCODE -ne 0) { Write-Output "FATAL: cargo build k5-cli failed (exit $LASTEXITCODE)"; exit 1 }
$exe = Join-Path $k5Target 'release\k5-cli.exe'
if (-not (Test-Path $exe)) { Write-Output "FATAL: k5-cli.exe missing at $exe"; exit 1 }
# The version marker k2-client's check reads (cli_install::check_binary):
# this release's, or the app would never run it.
$bytes = [IO.File]::ReadAllBytes($exe)
$marker = [Text.Encoding]::ASCII.GetBytes("K5_CLI_VERSION=$Version`0")
$text = [Text.Encoding]::ASCII.GetString($bytes)
if (-not $text.Contains([Text.Encoding]::ASCII.GetString($marker))) {
    Write-Output "FATAL: $exe carries no K5_CLI_VERSION=$Version marker"
    exit 1
}
Copy-Item -Force $exe (Join-Path $Bin "k5-cli-$Triple.exe")
Write-Output "staged k5-cli $Version"
exit 0
