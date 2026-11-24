# L7 C6/A3 rig on K2-WIN-AX41: K2 0.46.17 installed and "used", then the K5
# installer over it, then K5 uninstalled. Every check prints PASS or FAIL;
# the user PATH and the K2 home are restored or checked untouched.
param(
    [Parameter(Mandatory = $true)][string]$K2Setup,
    [Parameter(Mandatory = $true)][string]$K5Setup
)
$ErrorActionPreference = 'Continue'
$fails = 0
function Check([string]$what, [bool]$ok) {
    if ($ok) { Write-Output "PASS $what" } else { Write-Output "FAIL $what"; $script:fails++ }
}
$la = $env:LOCALAPPDATA
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$uninst = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
function RunValue([string]$n) { (Get-ItemProperty $run -Name $n -ErrorAction SilentlyContinue).$n }
function UserPath { [Environment]::GetEnvironmentVariable('Path', 'User') }
function PathHas([string]$dir) { ((UserPath) -split ';') | Where-Object { $_.TrimEnd('\') -ieq $dir.TrimEnd('\') } }

$savedPath = UserPath
[IO.File]::WriteAllText('D:\tmp\l7-rig-saved-path.txt', $savedPath)
$home2 = Join-Path $env:USERPROFILE '.k2'
$marker = Join-Path $home2 'l7-rig-marker'
New-Item -ItemType Directory -Force $home2 | Out-Null
[IO.File]::WriteAllText($marker, 'k2 home, untouched')
$homeBefore = (Get-ChildItem $home2 -Force | Measure-Object).Count

Check 'starts clean: no K2 or K5 installed' (-not (Test-Path "$la\K2") -and -not (Test-Path "$la\K5"))

# 1. K2 0.46.17, then what a used install has: the Run value the daemon
# writes, the CLI copy and k2.cmd the app's install writes, its bin on PATH.
Start-Process -Wait -FilePath $K2Setup -ArgumentList '/S'
Check 'K2 installed in LOCALAPPDATA\K2' (Test-Path "$la\K2\k2.exe")
Check 'K2 uninstall entry' (Test-Path "$uninst\K2")
New-Item -ItemType Directory -Force "$la\K2\bin", "$la\K2\cli" | Out-Null
Copy-Item -Force "$la\K2\_up_\cli\k2" "$la\K2\cli\k2"
$cmd = "@echo off`r`nsetlocal`r`nset `"K2_SCRIPT=$la\K2\cli\k2`"`r`nset `"K2_BASH=`"`r`n`"%K2_BASH%`" `"%K2_SCRIPT%`" %*`r`nexit /b 9009`r`n"
[IO.File]::WriteAllText("$la\K2\bin\k2.cmd", $cmd)
New-ItemProperty $run -Name 'K2 Daemon' -Value "`"$la\K2\k2-daemon.exe`" --keep-alive" -Force | Out-Null
[Environment]::SetEnvironmentVariable('Path', "$savedPath;$la\K2\bin", 'User')
Check 'K2 bin on the user PATH before' ([bool](PathHas "$la\K2\bin"))

# 2. K5 over it.
Start-Process -Wait -FilePath $K5Setup -ArgumentList '/S'
Start-Sleep -Seconds 2
Check 'K5 installed in LOCALAPPDATA\K5 (its own folder)' (Test-Path "$la\K5\k2.exe")
Check 'K5 ships the k5 program' (Test-Path "$la\K5\k5-cli.exe")
Check 'K5 uninstall entry' (Test-Path "$uninst\K5")
Check 'K2 folder gone' (-not (Test-Path "$la\K2"))
if (Test-Path "$la\K2") { Get-ChildItem -Recurse -Force "$la\K2" | Select-Object -First 20 FullName | Out-String | Write-Output }
Check 'K2 uninstall entry gone' (-not (Test-Path "$uninst\K2"))
Check 'K2 Daemon Run value gone' ($null -eq (RunValue 'K2 Daemon'))
Check 'K2 bin off the user PATH' (-not (PathHas "$la\K2\bin"))
Check 'K5 bin on the user PATH' ([bool](PathHas "$la\K5\bin"))
Check 'the rest of the user PATH kept, in order' ((((UserPath) -split ';') | Where-Object { $_ -and $_.TrimEnd('\') -ine "$la\K5\bin" }) -join ';' -eq (($savedPath -split ';') | Where-Object { $_ }) -join ';')
Check 'K2 home untouched (marker)' ((Test-Path $marker) -and ([IO.File]::ReadAllText($marker) -eq 'k2 home, untouched'))
Check 'K2 home untouched (entries)' ((Get-ChildItem $home2 -Force | Measure-Object).Count -eq $homeBefore)
Check 'K2 home is still a folder, not a junction' (-not ((Get-Item $home2 -Force).Attributes -band [IO.FileAttributes]::ReparsePoint))
Check 'no .k5 made by the installer' (-not (Test-Path (Join-Path $env:USERPROFILE '.k5')))
Check 'K2 Start menu shortcut gone' (-not (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\K2.lnk"))
$v = & "$la\K5\k5-cli.exe" --version 2>&1
Check "the k5 program runs: $v" ($LASTEXITCODE -eq 0)

# A second K5 install (an update over itself) changes nothing of the above.
Start-Process -Wait -FilePath $K5Setup -ArgumentList '/S'
Check 'reinstall: K5 bin on PATH once' (@(PathHas "$la\K5\bin").Count -eq 1)

# 3. K5 uninstalled.
New-ItemProperty $run -Name 'K5 Daemon' -Value "`"$la\K5\k2-daemon.exe`" --keep-alive" -Force | Out-Null
New-Item -ItemType Directory -Force "$la\K5\bin" | Out-Null
Copy-Item -Force "$la\K5\k5-cli.exe" "$la\K5\bin\k5.exe"
cmd /c mklink /H "$la\K5\bin\k2.exe" "$la\K5\bin\k5.exe" | Out-Null
Start-Process -Wait -FilePath "$la\K5\uninstall.exe" -ArgumentList '/S', "_?=$la\K5"
Remove-Item -Force "$la\K5\uninstall.exe" -ErrorAction SilentlyContinue
Remove-Item "$la\K5" -ErrorAction SilentlyContinue
Check 'uninstall: K5 Daemon Run value gone' ($null -eq (RunValue 'K5 Daemon'))
Check 'uninstall: K5 bin off the user PATH' (-not (PathHas "$la\K5\bin"))
Check 'uninstall: bin commands gone' (-not (Test-Path "$la\K5\bin"))
Check 'uninstall: K5 folder gone' (-not (Test-Path "$la\K5"))
Check 'uninstall: K2 home untouched' ((Test-Path $marker))

# Restore.
[Environment]::SetEnvironmentVariable('Path', $savedPath, 'User')
Remove-Item -Force $marker
Write-Output "RIG: $fails failed"
exit $fails
