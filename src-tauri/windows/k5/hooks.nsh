; The K5 installer's hooks (the k5 brand only; dark: no k2-brand build reads
; this file). src-tauri/windows/hooks.nsh stays the k2 brand's, unchanged.
; scripts/windows/build-nsis-release.ps1 -Brand k5 points Tauri here
; (src-tauri/windows/k5/tauri.conf.json).
;
; What it adds to K2's hooks (C6, A3):
; - K5 takes K2's place: K2's own uninstaller runs, silently, in the folder
;   K2's installer recorded (Software\k2\K2; %LOCALAPPDATA%\K2 when none):
;   it stops K2's programs, removes its files, shortcuts and uninstall
;   entry, and keeps its app data. Then the "K2 Daemon" Run value, K2's
;   commands in %LOCALAPPDATA%\K2\bin and its CLI copy go, and the folders
;   when nothing else is in them. The K2 home (%USERPROFILE%\.k2) is never touched: K5's
;   daemon moves it at its first boot and makes the .k2 junction itself.
; - K5's own install folder is %LOCALAPPDATA%\K5 (Tauri's per-user default
;   for the product name), never K2's.
; - PATH: %LOCALAPPDATA%\K5\bin is put on the user PATH (HKCU\Environment,
;   then WM_SETTINGCHANGE), and K2's bin taken off. The app's CLI install
;   puts the commands there (k5.exe and k2.exe, or the launchers) and heals
;   PATH itself too. A user PATH too long for NSIS's strings is left alone
;   (reading it would cut it): the app's heal adds the entry then.
; - Uninstall: the Run value "K5 Daemon", the bin folder's K2 commands, the
;   CLI copy, and the PATH entry.
;
; No plugins, as in K2's hooks: Tauri signs only its own, and Smart App
; Control blocks an unsigned DLL in a signed installer.

!define K5_RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
; k2_client::win_autostart::RUN_VALUE under the k5 brand (L1's
; brand::ids::WIN_RUN_VALUE).
!define K5_RUN_VALUE "K5 Daemon"
!define K5_OLD_RUN_VALUE "K2 Daemon"
; Where K2's installer recorded K2's folder (Tauri's MANUPRODUCTKEY:
; Software\<identifier's middle part>\<product>, so Software\k2\K2): a
; person can have chosen another folder than the default.
!define K5_OLD_RECORD "Software\k2\K2"
!define K5_OLD_DEFAULT_DIR "$LOCALAPPDATA\K2"
!define K5_OLD_UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\K2"
; K2's and K5's CLI folders (bin\ and cli\) are under the brand's root in
; %LOCALAPPDATA%, wherever the app itself is
; (k2_client::win_cli::install_root).
!define K5_OLD_HOME "$LOCALAPPDATA\K2"
!define K5_HOME "$LOCALAPPDATA\${PRODUCTNAME}"

; $R0 "add" or "remove", $R1 the folder. Edits the user PATH, case
; ignored, a trailing \ ignored; writes and broadcasts only on a change.
!macro K5_PATH_EDIT_FN UN
Function ${UN}k5PathEdit
  Push $R2
  Push $R3
  Push $R4
  Push $R5
  Push $R6
  Push $R7
  Push $R8
  ClearErrors
  ReadRegStr $R2 HKCU "Environment" "Path"
  ; Too long to have been read whole: never write it back cut.
  StrLen $R5 $R2
  IntOp $R8 ${NSIS_MAX_STRLEN} - 2
  ; At or past the limit: out. Shorter: go on.
  IntCmp $R5 $R8 out 0 out
  StrCpy $R3 ""
  StrCpy $R4 0
  StrCpy $R6 $R2
  next:
    StrCmp $R6 "" walked
    StrCpy $R7 0
  find:
    StrCpy $R8 $R6 1 $R7
    StrCmp $R8 "" cut
    StrCmp $R8 ";" cut
    IntOp $R7 $R7 + 1
    Goto find
  cut:
    StrCpy $R5 $R6 $R7
    IntOp $R7 $R7 + 1
    StrCpy $R6 $R6 "" $R7
    StrCmp $R5 "" next
    StrCmp $R5 $R1 drop
    StrCmp $R5 "$R1\" drop
    StrCmp $R3 "" 0 +3
    StrCpy $R3 $R5
    Goto next
    StrCpy $R3 "$R3;$R5"
    Goto next
  drop:
    StrCpy $R4 1
    Goto next
  walked:
  StrCmp $R0 "add" 0 removing
    IntCmp $R4 1 out
    StrCmp $R3 "" 0 +3
    StrCpy $R3 $R1
    Goto write
    StrCpy $R3 "$R3;$R1"
    Goto write
  removing:
    IntCmp $R4 1 0 out out
  write:
    WriteRegExpandStr HKCU "Environment" "Path" $R3
    SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000
  out:
  Pop $R8
  Pop $R7
  Pop $R6
  Pop $R5
  Pop $R4
  Pop $R3
  Pop $R2
FunctionEnd
!macroend
!insertmacro K5_PATH_EDIT_FN ""
!insertmacro K5_PATH_EDIT_FN "un."

; frpc.exe out of the way before the new one is written (0.47.6). The name to
; clear is pushed before the Call. Tries Delete a few times while a just-killed
; frpc lets go. Still held: renames it aside to <name>.old-<n> (Windows lets a
; running exe be renamed) so the new file can be written, and lets the aside
; copy go at reboot under its own name. Never Delete /REBOOTOK the name itself:
; that queued delete ran at the next reboot and removed the NEW frpc.exe.
; Asides left by an earlier install go first. No plugins (see above).
Function k5ClearFrpc
  Exch $R0
  Push $R1
  Push $R2
  Delete "$INSTDIR\$R0.old-*"
  StrCpy $R1 0
  k5cf_try:
    IfFileExists "$INSTDIR\$R0" 0 k5cf_done
    Delete "$INSTDIR\$R0"
    IfFileExists "$INSTDIR\$R0" 0 k5cf_done
    IntOp $R1 $R1 + 1
    IntCmp $R1 5 k5cf_aside 0 k5cf_aside
    Sleep 400
    Goto k5cf_try
  k5cf_aside:
    StrCpy $R2 0
  k5cf_pick:
    IntOp $R2 $R2 + 1
    IntCmp $R2 50 k5cf_done 0 k5cf_done
    IfFileExists "$INSTDIR\$R0.old-$R2" k5cf_pick
    ClearErrors
    Rename "$INSTDIR\$R0" "$INSTDIR\$R0.old-$R2"
    IfErrors k5cf_done
    Delete /REBOOTOK "$INSTDIR\$R0.old-$R2"
  k5cf_done:
  Pop $R2
  Pop $R1
  Pop $R0
FunctionEnd

; K2's commands in a bin folder: its launchers, and its k5 program's names.
!macro K5_REMOVE_COMMANDS DIR
  Delete "${DIR}\k2.cmd"
  Delete "${DIR}\k5.cmd"
  Delete "${DIR}\k2so.cmd"
  Delete "${DIR}\k2.exe"
  Delete "${DIR}\k5.exe"
  RMDir "${DIR}"
!macroend

; The apps and the k2.exe / k5.exe commands are stopped WITHOUT /T: K2 0.46.20 runs
; this setup as its child (Download K5), and K5's updater runs the next one as the
; app's, so /T on k2.exe or the app would kill this setup itself. Their own children
; are the daemon's tree (stopped with /T below) and WebView2, which ends with its host.
; K2's uninstaller, run from POSTINSTALL, still says /T on k2.exe: by then no k2.exe
; is running, so it reaches nothing of ours.
!macro K5_KILL_ALL
  ExecShellWait "open" "taskkill.exe" "/F /IM k2.exe" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k5.exe" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM ${MAINBINARYNAME}.exe" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-daemon.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM frpc.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-export.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-deckrender.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k2-scenerender.exe /T" SW_HIDE
  Sleep 800
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro K5_KILL_ALL
  Delete /REBOOTOK "$INSTDIR\${MAINBINARYNAME}.exe"
  Delete /REBOOTOK "$INSTDIR\k2-daemon.exe"
  Push "frpc.exe"
  Call k5ClearFrpc
  Delete /REBOOTOK "$INSTDIR\k2-export.exe"
  Delete /REBOOTOK "$INSTDIR\k2-deckrender.exe"
  Delete /REBOOTOK "$INSTDIR\k2-scenerender.exe"
  Delete /REBOOTOK "$INSTDIR\k5-cli.exe"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; K5 takes K2's place: K2's folder as K2's installer recorded it, else
  ; the default; never K5's own.
  StrCpy $1 ""
  ReadRegStr $1 HKCU "${K5_OLD_RECORD}" ""
  StrCmp $1 "" 0 +2
  StrCpy $1 "${K5_OLD_DEFAULT_DIR}"
  StrCmp $1 "$INSTDIR" k5_old_left
  ; K2's own uninstaller, in its folder; in place (_?=, which also names
  ; the folder it uninstalls), so ExecWait waits; silent keeps K2's app data.
  IfFileExists "$1\uninstall.exe" 0 k5_old_left
  ExecWait '"$1\uninstall.exe" /S _?=$1'
  Delete "$1\uninstall.exe"
  RMDir "$1"
  k5_old_left:
  ; Its uninstall entry, should the uninstaller have been missing.
  ReadRegStr $0 HKCU "${K5_OLD_UNINSTKEY}" "UninstallString"
  StrCmp $0 "" +2
  DeleteRegKey HKCU "${K5_OLD_UNINSTKEY}"
  DeleteRegValue HKCU "${K5_RUN_KEY}" "${K5_OLD_RUN_VALUE}"
  ; K2's commands and CLI copy, under K2's root.
  StrCmp "${K5_OLD_HOME}" "${K5_HOME}" k5_old_done
  !insertmacro K5_REMOVE_COMMANDS "${K5_OLD_HOME}\bin"
  RMDir /r "${K5_OLD_HOME}\cli"
  RMDir "${K5_OLD_HOME}"
  StrCpy $R0 "remove"
  StrCpy $R1 "${K5_OLD_HOME}\bin"
  Call k5PathEdit
  k5_old_done:
  ; K5's commands' folder on the user PATH.
  CreateDirectory "${K5_HOME}\bin"
  StrCpy $R0 "add"
  StrCpy $R1 "${K5_HOME}\bin"
  Call k5PathEdit
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro K5_KILL_ALL
  ; frpc.exe copies an update set aside (k5ClearFrpc), so the folder can go.
  Delete "$INSTDIR\frpc.exe.old-*"
  DeleteRegValue HKCU "${K5_RUN_KEY}" "${K5_RUN_VALUE}"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    Delete "$INSTDIR\k5-cli.exe"
    !insertmacro K5_REMOVE_COMMANDS "${K5_HOME}\bin"
    RMDir /r "${K5_HOME}\cli"
    StrCpy $R0 "remove"
    StrCpy $R1 "${K5_HOME}\bin"
    Call un.k5PathEdit
    RMDir "${K5_HOME}"
    RMDir "$INSTDIR"
  ${EndIf}
!macroend
