# build-nsis-release.ps1: build the K2 Windows NSIS installer (Beta) on the
# Windows build box. Run by scripts/windows-nsis-build.sh over ssh, from the
# release tag's checkout; never by hand on a box with signing keys.
#
# No signing keys live on a build box. The Mac that runs release.sh minisigns
# the installer for the updater (scripts/windows-patch-latest-json.sh).
#
# Without -Sign the files are not Authenticode-signed. With -Sign, Tauri
# calls k2-sign-remote.ps1 for every file it signs, which hands the file to the
# release Mac and waits (scripts/lib/windows-sign-broker.sh). -Sign is only
# ever passed by windows-nsis-build.sh, which runs that broker; a dev or test
# build never sets a sign command and never waits for one.
#
# Mirrors macOS release.sh Step 2 / 2.5: the web UI, a release k2-daemon
# staged as a Tauri externalBin next to frpc, then `tauri build --bundles
# nsis`. Prints ALL_OK and INSTALLER=<path> on success.
#
# Defaults are K2-WIN-AX41's layout (everything on the D: Dev Drive).
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Tree = 'D:\src\K2',
    [string]$Target = 'D:\target',
    [string]$CargoHome = 'D:\cargo',
    [string]$RustupHome = 'D:\rustup',
    [string]$Temp = 'D:\tmp',
    # Cross-brand sign-in (0.46.20): a file holding the partner zone list,
    # copied here by windows-nsis-build.sh from the release Mac's .env. Read
    # into VITE_K2_SERVED_ZONES for vite:build, deleted at once, never printed.
    [string]$ServedZonesFile = '',
    [switch]$Sign,
    [string]$SignRoot = 'D:\k2sign',
    # Run first, on its own, before the Mac's signing broker starts: stop an earlier
    # build, empty the signing folders, and exit.
    [switch]$Prepare,
    # The brand (brand/<id>/brand.toml). k2, the default, builds exactly
    # what it always did. k5 also builds the k5 command's program and uses
    # the k5 installer (src-tauri/windows/k5/: its hooks and Tauri
    # overlay). No other brand has a Windows build.
    [string]$Brand = 'k2',
    # More Tauri config files merged last (the brand's app identity overlay
    # until the build makes one from the brand file).
    [string[]]$ExtraConfig = @(),
    # The setup file's name as the Mac's release names it
    # (scripts/lib/release-names.sh K2RN_SETUP_EXE, lane L8). Optional: the
    # same name is made here from the brand file, and a given one must
    # equal it.
    [string]$SetupExe = ''
)
$ErrorActionPreference = 'Stop'
$Triple = 'x86_64-pc-windows-msvc'

$pidFile = Join-Path $Temp 'k2-nsis-build.pid'

function Fail([string]$msg) {
    Write-Output "FATAL: $msg"
    if (Test-Path -LiteralPath $pidFile) { Remove-Item -LiteralPath $pidFile -Force }
    exit 1
}

# A dropped ssh doesn't stop a build on Windows. Without this, an earlier run keeps
# compiling, holds cargo's lock, and can still send sign requests. The pid file holds the
# pid and the process's start time, and the command line must be this script: a pid
# Windows has reused for something else is left alone.
function Stop-EarlierBuild {
    if (-not (Test-Path -LiteralPath $pidFile)) { return }
    $saved = (Get-Content -LiteralPath $pidFile -Raw).Trim() -split ' '
    Remove-Item -LiteralPath $pidFile -Force
    if ($saved.Count -ne 2 -or $saved[0] -eq "$PID") { return }
    $proc = Get-CimInstance Win32_Process -Filter "ProcessId = $([int]$saved[0])" -ErrorAction SilentlyContinue
    if ($proc -and $proc.CreationDate.ToUniversalTime().Ticks -eq [int64]$saved[1] -and $proc.CommandLine -like '*build-nsis-release.ps1*') {
        Write-Output "stopping an earlier build still running here (pid $($saved[0]))"
        & taskkill.exe /F /T /PID $saved[0] | Out-Null
        $global:LASTEXITCODE = 0
    }
}

if ($Prepare) {
    Stop-EarlierBuild
    foreach ($d in 'outbox', 'inbox') {
        $p = Join-Path $SignRoot $d
        if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $p | Out-Null
    }
    # Only this run's log: it is the record of what Tauri asked to have signed.
    $signLog = Join-Path $SignRoot 'sign.log'
    if (Test-Path -LiteralPath $signLog) { Remove-Item -LiteralPath $signLog -Force }
    Write-Output 'PREPARED'
    exit 0
}

function Run([string]$name, [scriptblock]$cmd) {
    Write-Output "=== $name ($(Get-Date -Format T))"
    & $cmd
    if ($LASTEXITCODE -ne 0) { Fail "$name failed (exit $LASTEXITCODE)" }
}

# A clean environment: no K2_* / K2SO_* from the ssh session, and no
# updater key even if someone set one (the build must not sign).
Get-ChildItem Env: | Where-Object { $_.Name -match '^(K2(SO)?_|TAURI_SIGNING_)' } |
    ForEach-Object { Remove-Item "Env:$($_.Name)" }
$env:CARGO_HOME = $CargoHome
$env:RUSTUP_HOME = $RustupHome
$env:CARGO_TARGET_DIR = $Target
$env:TEMP = $Temp
$env:TMP = $Temp
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
$env:CMAKE_GENERATOR = 'Ninja'
$env:CMAKE_POLICY_VERSION_MINIMUM = '3.5'
$env:CARGO_TERM_COLOR = 'never'
$machine = [Environment]::GetEnvironmentVariable('Path', 'Machine')
$user = [Environment]::GetEnvironmentVariable('Path', 'User')
$env:Path = "$CargoHome\bin;C:\Program Files\Git\cmd;C:\Program Files\LLVM\bin;C:\Program Files\CMake\bin;$machine;$user"

Set-Location $Tree
Write-Output "tree=$Tree target=$Target version=$Version brand=$Brand"

# The brand. k2: nothing set, the default build. k5: K2_BRAND_DIR for every
# cargo and Tauri step below (set after the clean-up above), and the k5
# installer's folder. Either: the product name the installer is named by.
$k5Dir = $null
if ($Brand -eq 'k5') { $k5Dir = Join-Path $Tree 'src-tauri\windows\k5' }
if ($Brand -ne 'k2' -and -not $k5Dir) { Fail "no Windows build of brand '$Brand' (only k2 and k5 carry the shell CLI there)" }
$brandFile = Join-Path $Tree "brand\$Brand\brand.toml"
if (-not (Test-Path $brandFile)) { Fail "no brand file at $brandFile" }
if ($Brand -ne 'k2') { $env:K2_BRAND_DIR = Split-Path $brandFile }
# [names] product, as scripts/brand-values.mjs reads it: the first
# product = "..." line of the file ([names] is its first table).
$m = Select-String -Path $brandFile -Pattern '^product = "([^"]+)"' | Select-Object -First 1
if (-not $m) { Fail "$brandFile has no [names] product" }
$Product = $m.Matches[0].Groups[1].Value
# The file name stem, as release-names.sh makes K2RN_STEM: a space becomes
# "."; anything else outside [A-Za-z0-9._-] is refused.
$Stem = $Product.Replace(' ', '.')
if ($Stem -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$') { Fail "the product name '$Product' ($brandFile) can't name a release file" }
$SetupName = "${Stem}_${Version}_x64-setup.exe"
if ($SetupExe -and $SetupExe -ne $SetupName) { Fail "-SetupExe $SetupExe, but the brand names the setup $SetupName" }
# The app's program. k2: k2.exe, as always (cargo bin k2, no mainBinaryName). Another
# brand: its [package] gui_binary (k5-app for k5), Tauri's mainBinaryName, so the app is
# never confused with the k5.exe / k2.exe commands the CLI install puts in bin, and the
# installer's and K2's taskkills name one or the other.
$GuiBinary = 'k2'
if ($Brand -ne 'k2') {
    $inPackage = $false
    foreach ($line in Get-Content $brandFile) {
        if ($line -match '^\s*\[([^\]]+)\]') { $inPackage = ($Matches[1] -eq 'package'); continue }
        if ($inPackage -and $line -match '^gui_binary = "([a-z][a-z0-9-]*)"\s*$') { $GuiBinary = $Matches[1] }
    }
    if ($GuiBinary -eq 'k2') { Fail "$brandFile has no [package] gui_binary (the app's program name)" }
}
$MainExe = "$GuiBinary.exe"

Stop-EarlierBuild
$self = Get-CimInstance Win32_Process -Filter "ProcessId = $PID"
[IO.File]::WriteAllText($pidFile, "$PID $($self.CreationDate.ToUniversalTime().Ticks)")

# The checkout must be the version we were asked for (Tauri names the
# installer from it).
$pkg = (Get-Content package.json -Raw | ConvertFrom-Json).version
$cargo = (Select-String -Path src-tauri\Cargo.toml -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if ($pkg -ne $Version -or $cargo -ne $Version) {
    Fail "checkout is package.json=$pkg src-tauri/Cargo.toml=$cargo, expected $Version"
}

$bin = Join-Path $Tree 'src-tauri\binaries'
$frpc = Join-Path $bin "frpc-$Triple.exe"
if (-not (Test-Path $frpc)) { Fail "frpc sidecar missing at $frpc (windows-nsis-build.sh stages it)" }
# The DeepFilterNet3 weights (noise removal), staged and checked on the Mac.
foreach ($f in 'dfn3_ll.nnef.tar', 'NOTICE', 'LICENSE-MIT', 'LICENSE-APACHE') {
    $p = Join-Path $Tree "src-tauri\dfn3\$f"
    if (-not (Test-Path $p)) { Fail "dfn3\$f missing at $p (windows-nsis-build.sh stages it)" }
}

$nsisDir = Join-Path $Target 'release\bundle\nsis'
$setup = Join-Path $nsisDir $SetupName
# A stale installer of any version must never pass for this one.
if (Test-Path $nsisDir) { Get-ChildItem $nsisDir -Filter "${Stem}_*_x64-setup.exe" | Remove-Item -Force }

function Stop-BgProcess($proc) {
    if ($null -ne $proc -and -not $proc.HasExited) {
        & taskkill.exe /F /T /PID $proc.Id | Out-Null
        $global:LASTEXITCODE = 0
    }
}

function Flush-BgLogs([string]$tag, [string]$outLog, [string]$errLog) {
    foreach ($log in $outLog, $errLog) {
        if (Test-Path -LiteralPath $log) {
            foreach ($line in Get-Content -LiteralPath $log -ErrorAction SilentlyContinue) {
                Write-Output "  [$tag] $line"
            }
            Remove-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue
        }
    }
}

Run 'bun install' { bun install --frozen-lockfile }
if ($ServedZonesFile -ne '') {
    if (-not (Test-Path $ServedZonesFile)) { Fail "the partner zone list file is missing ($ServedZonesFile)" }
    $env:VITE_K2_SERVED_ZONES = (Get-Content -Raw -Path $ServedZonesFile).Trim()
    Remove-Item -Force $ServedZonesFile
    if ([string]::IsNullOrWhiteSpace($env:VITE_K2_SERVED_ZONES)) { Fail 'the partner zone list file was empty' }
    Write-Output 'partner zone list: set (value not printed)'
}
# R1 (A-V2): overlap vite:build (and, for brand k5, the brand stage script in
# its own Cargo target dir) with the daemon + workers build. Clear
# VITE_K2_SERVED_ZONES in the parent right after spawning vite:build so only
# the frontend process inherits it.
$viteOut = Join-Path $Temp "k2-vite-build-$PID.out.log"
$viteErr = Join-Path $Temp "k2-vite-build-$PID.err.log"
Write-Output "=== vite:build (background, $(Get-Date -Format T))"
$viteProc = Start-Process -FilePath 'powershell.exe' -ArgumentList @(
    '-NoProfile', '-ExecutionPolicy', 'Bypass', '-Command', '& bun run vite:build; exit $LASTEXITCODE'
) -WorkingDirectory $Tree -NoNewWindow -PassThru -RedirectStandardOutput $viteOut -RedirectStandardError $viteErr
$null = $viteProc.Handle
Remove-Item Env:VITE_K2_SERVED_ZONES -ErrorAction SilentlyContinue

$stageProc = $null
$stageOut = Join-Path $Temp "k2-brand-stage-$PID.out.log"
$stageErr = Join-Path $Temp "k2-brand-stage-$PID.err.log"
if ($k5Dir) {
    $stageScript = Join-Path $k5Dir 'stage.ps1'
    Write-Output "=== k5 stage (background, $(Get-Date -Format T))"
    $stageProc = Start-Process -FilePath 'powershell.exe' -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$stageScript`"",
        '-Target', "`"$Target`"", '-Bin', "`"$bin`"", '-Triple', "`"$Triple`"",
        '-Version', "`"$Version`"", '-Jobs', '2'
    ) -WorkingDirectory $Tree -NoNewWindow -PassThru -RedirectStandardOutput $stageOut -RedirectStandardError $stageErr
    $null = $stageProc.Handle
}

# The daemon and the document workers it starts from beside its own exe
# (k2-export: exports; k2-deckrender: slide previews; k2-scenerender: 3D
# previews), in one cargo call as on macOS (one feature resolution).
Write-Output "=== cargo build k2-daemon + workers ($(Get-Date -Format T))"
cargo build --release -p k2-daemon --bin k2-daemon `
    -p k2-export --bin k2-export `
    -p k2-deckrender --bin k2-deckrender `
    -p k2-scenerender --bin k2-scenerender
if ($LASTEXITCODE -ne 0) {
    $cargoRc = $LASTEXITCODE
    Stop-BgProcess $viteProc
    Stop-BgProcess $stageProc
    Flush-BgLogs 'vite' $viteOut $viteErr
    if ($null -ne $stageProc) { Flush-BgLogs 'stage' $stageOut $stageErr }
    Fail "cargo build k2-daemon + workers failed (exit $cargoRc)"
}

$viteProc.WaitForExit()
Flush-BgLogs 'vite' $viteOut $viteErr
if ($viteProc.ExitCode -ne 0) {
    Stop-BgProcess $stageProc
    if ($null -ne $stageProc) { Flush-BgLogs 'stage' $stageOut $stageErr }
    Fail "vite:build failed (exit $($viteProc.ExitCode))"
}

if ($null -ne $stageProc) {
    $stageProc.WaitForExit()
    Flush-BgLogs 'stage' $stageOut $stageErr
    if ($stageProc.ExitCode -ne 0) {
        Fail "k5 stage failed (exit $($stageProc.ExitCode))"
    }
}
foreach ($side in 'k2-daemon', 'k2-export', 'k2-deckrender', 'k2-scenerender') {
    $exe = Join-Path $Target "release\$side.exe"
    if (-not (Test-Path $exe)) { Fail "$side.exe missing at $exe" }
    # Tauri externalBin: binaries/<name>-<triple>.exe, installed as <name>.exe.
    Copy-Item -Force $exe (Join-Path $bin "$side-$Triple.exe")
}
# Another brand: the app's identity from the brand file (scripts/brand-values.mjs tauri:
# product, identifier, the updater's feed and keys, the shell CLI's copy), then the
# Windows file again (the overlay carries app.windows, and a JSON merge patch replaces a
# list whole: without it a K5 build gets native frames over our own title bar), then the
# k5 installer's overlay (its externalBin list with the k5 command's program, its hooks: after the Windows
# file, whose lists it replaces), then the app's program name. k2: none of it.
$configs = @()
if ($k5Dir) {
    $brandConf = Join-Path $Temp 'k2-nsis-brand.json'
    Run 'brand overlay' { bun scripts/brand-values.mjs tauri --out $brandConf }
    $overlay = Get-Content -Raw $brandConf | ConvertFrom-Json
    if ($overlay.productName -ne $Product) { Fail "the brand overlay names the product '$($overlay.productName)', the brand file '$Product'" }
    # The release override empties beforeBuildCommand (vite ran above), so the brand's copy
    # of the shell CLI, which the overlay's command writes first, is written here.
    $before = [string]$overlay.build.beforeBuildCommand
    if ($before -notmatch '^bash (scripts/build-cli\.sh) --brand ([a-z0-9-]+) --out (\S+) && ') { Fail "the brand overlay's beforeBuildCommand doesn't start with the shell CLI's copy: $before" }
    $cliArgs = @($Matches[1], '--brand', $Matches[2], '--out', $Matches[3])
    $gitBash = 'C:\Program Files\Git\bin\bash.exe'
    if (-not (Test-Path -LiteralPath $gitBash)) { Fail "no Git Bash at $gitBash (the brand's shell CLI copy needs it)" }
    # build-cli.sh runs `python3`. A Windows Python is python.exe (python3 is the Store's
    # stub), so Git Bash gets a python3 that runs the real one, found by the py launcher.
    $realPy = (& py -3 -c 'import sys; print(sys.executable)' 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $realPy -or -not (Test-Path -LiteralPath $realPy.Trim())) { Fail 'no Python 3 (py -3) for the shell CLI build' }
    $shim = Join-Path $Temp 'k2-py3-shim'
    New-Item -ItemType Directory -Force $shim | Out-Null
    $realPy = $realPy.Trim()
    $unixPy = '/' + $realPy.Substring(0, 1).ToLower() + $realPy.Substring(2).Replace('\', '/')
    [IO.File]::WriteAllText((Join-Path $shim 'python3'), "#!/bin/sh`nexec `"$unixPy`" `"`$@`"`n")
    $savedPath = $env:Path
    $env:Path = "$shim;$env:Path"
    Run "brand shell CLI ($($Matches[3]))" { & $gitBash @cliArgs }
    $env:Path = $savedPath
    $mainConf = Join-Path $Temp 'k2-nsis-main-binary.json'
    [IO.File]::WriteAllText($mainConf, (@{ mainBinaryName = $GuiBinary } | ConvertTo-Json))
    $configs += @('--config', $brandConf, '--config', (Join-Path $Tree 'src-tauri\tauri.windows.conf.json'),
        '--config', (Join-Path $k5Dir 'tauri.conf.json'), '--config', $mainConf)
}
foreach ($c in $ExtraConfig) { $configs += @('--config', $c) }

# beforeBuildCommand emptied: vite already ran above. A config file, not an
# inline JSON argument (PowerShell 5.1 mangles quotes in native arguments).
$override = Join-Path $Temp 'k2-nsis-build-override.json'
# Tauri signs k2.exe in place, and cargo doesn't relink a file it thinks is fresh. So
# a re-run could hand an already-signed k2.exe to the signer (refused), or put an
# earlier run's signature in an unsigned build. Always start from a fresh link.
# (PowerShell names are case-blind: the path never reuses $MainExe's name.)
foreach ($m in @('k2.exe', $MainExe) | Select-Object -Unique) {
    $staleApp = Join-Path $Target "release\$m"
    if (Test-Path -LiteralPath $staleApp) { Remove-Item -LiteralPath $staleApp -Force }
}

$config = @{ build = @{ beforeBuildCommand = '' } }
if ($Sign) {
    # The folders were emptied by -Prepare, before the broker started. Emptying them
    # here could lose a request.
    # The object form: Tauri passes each argument as it is, and puts the file at %1.
    $config.bundle = @{ windows = @{ signCommand = @{
        cmd = 'powershell'
        # -Root: the folders this build prepared and the release Mac's broker reads; without
        # it the sign command used its own default (D:\k2sign) whatever -SignRoot said.
        args = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $Tree 'scripts\windows\k2-sign-remote.ps1'), '-Root', $SignRoot, '%1')
    } } }
    Write-Output "signing through the release Mac: every signed file goes via $SignRoot"
}
[IO.File]::WriteAllText($override, ($config | ConvertTo-Json -Depth 6))
# The release override goes last, so no brand overlay can drop the sign command.
Run 'tauri build nsis' { bunx tauri build --bundles nsis @configs --config $override }

# (The k5 command's program is staged and checked by the k5 installer's stage.ps1.)
$peers = @($MainExe, 'k2-daemon.exe', 'frpc.exe', 'k2-export.exe', 'k2-deckrender.exe', 'k2-scenerender.exe')
foreach ($peer in $peers) {
    if (-not (Test-Path (Join-Path $Target "release\$peer"))) { Fail "$peer missing from $Target\release after tauri build" }
}
if (-not (Test-Path $setup)) {
    Get-ChildItem $nsisDir -ErrorAction SilentlyContinue | Format-Table Name, Length | Out-String | Write-Output
    Fail "expected installer missing: $setup"
}
$len = (Get-Item $setup).Length
Write-Output "INSTALLER=$setup ($len bytes)"
Remove-Item -LiteralPath $pidFile -Force
Write-Output 'ALL_OK'
exit 0
