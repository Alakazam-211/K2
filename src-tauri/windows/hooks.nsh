; Kill the detached daemon before NSIS writes %LOCALAPPDATA%\K2\*.
; k2-daemon is spawned with CREATE_NEW_PROCESS_GROUP, so closing or
; uninstalling k2.exe leaves it running and locks k2-daemon.exe
; ("Error opening file for writing").
;
; /T on the daemon is not enough: frpc is often already orphaned
; (daemon died, tunnel left running) and NSIS then cannot write
; $INSTDIR\frpc.exe. Kill the bundled name too. A stray user frpc
; of the same image name is rare; install would fail either way.
;
; ExecShellWait, hidden, and not nsExec: nsExec is a plugin DLL that NSIS unpacks
; and loads, and Tauri signs only its own five plugins. An unsigned DLL in a signed
; installer is what Smart App Control blocks, and it fails our release gate.

; frpc.exe out of the way before the new one is written (0.47.6). The name to
; clear is pushed before the Call. Tries Delete a few times while a just-killed
; frpc lets go. Still held: renames it aside to <name>.old-<n> (Windows lets a
; running exe be renamed) so the new file can be written, and lets the aside
; copy go at reboot under its own name. Never Delete /REBOOTOK the name itself:
; that queued delete ran at the next reboot and removed the NEW frpc.exe.
; Asides left by an earlier install go first. No plugins (see above).
Function k2ClearFrpc
  Exch $R0
  Push $R1
  Push $R2
  Delete "$INSTDIR\$R0.old-*"
  StrCpy $R1 0
  k2cf_try:
    IfFileExists "$INSTDIR\$R0" 0 k2cf_done
    Delete "$INSTDIR\$R0"
    IfFileExists "$INSTDIR\$R0" 0 k2cf_done
    IntOp $R1 $R1 + 1
    IntCmp $R1 5 k2cf_aside 0 k2cf_aside
    Sleep 400
    Goto k2cf_try
  k2cf_aside:
    StrCpy $R2 0
  k2cf_pick:
    IntOp $R2 $R2 + 1
    IntCmp $R2 50 k2cf_done 0 k2cf_done
    IfFileExists "$INSTDIR\$R0.old-$R2" k2cf_pick
    ClearErrors
    Rename "$INSTDIR\$R0" "$INSTDIR\$R0.old-$R2"
    IfErrors k2cf_done
    Delete /REBOOTOK "$INSTDIR\$R0.old-$R2"
  k2cf_done:
  Pop $R2
  Pop $R1
  Pop $R0
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  ExecShellWait "open" "taskkill.exe" "/F /IM k2.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-daemon.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM frpc.exe /T" SW_HIDE
  ; The document workers (export, slide and 3D previews) run beside the
  ; daemon; one still busy would hold its exe.
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-export.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-deckrender.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-scenerender.exe /T" SW_HIDE
  Sleep 800
  Delete /REBOOTOK "$INSTDIR\k2.exe"
  Delete /REBOOTOK "$INSTDIR\k2-daemon.exe"
  Push "frpc.exe"
  Call k2ClearFrpc
  Delete /REBOOTOK "$INSTDIR\k2-export.exe"
  Delete /REBOOTOK "$INSTDIR\k2-deckrender.exe"
  Delete /REBOOTOK "$INSTDIR\k2-scenerender.exe"
!macroend

; K2's command-line tools (the `k2` CLI agents call) are a bash script:
; without Git for Windows they can't run. Say so once, plainly, at the end
; of the install, and offer the download page. Silent installs skip the
; question (/SD IDNO).
!macro NSIS_HOOK_POSTINSTALL
  StrCpy $0 ""
  ReadRegStr $0 HKLM "SOFTWARE\GitForWindows" "InstallPath"
  StrCmp $0 "" 0 k2_git_check
  ReadRegStr $0 HKCU "SOFTWARE\GitForWindows" "InstallPath"
  StrCmp $0 "" 0 k2_git_check
  StrCpy $0 "$LOCALAPPDATA\Programs\Git"
  k2_git_check:
  IfFileExists "$0\bin\bash.exe" k2_git_ok
  IfFileExists "$PROGRAMFILES64\Git\bin\bash.exe" k2_git_ok
  MessageBox MB_YESNO|MB_ICONINFORMATION "K2's command-line tools need Git for Windows (Git Bash).$\r$\n$\r$\nK2 itself runs without it, but agents can't use the k2 command until it's installed.$\r$\n$\r$\nOpen the download page (https://git-scm.com/download/win) now?" /SD IDNO IDNO k2_git_ok
  ExecShell "open" "https://git-scm.com/download/win"
  k2_git_ok:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ExecShellWait "open" "taskkill.exe" "/F /IM k2.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-daemon.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM frpc.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-export.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-deckrender.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-scenerender.exe /T" SW_HIDE
  Sleep 800
  ; frpc.exe copies an update set aside (k2ClearFrpc), so the folder can go.
  Delete "$INSTDIR\frpc.exe.old-*"
  ; The daemon's logon autostart (k2_client::win_autostart).
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "K2 Daemon"
!macroend
