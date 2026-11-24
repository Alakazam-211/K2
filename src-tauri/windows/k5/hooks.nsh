; The K5 installer's hooks (the k5 brand only; dark: no k2-brand build reads
; this file). src-tauri/windows/hooks.nsh stays the k2 brand's, unchanged.
; scripts/windows/build-nsis-release.ps1 -Brand k5 points Tauri here
; (src-tauri/windows/k5/tauri.conf.json).
;
; What it adds to K2's hooks (C6, A3):
; - K5 takes K2's place: K2's own uninstaller runs, silently (it stops K2's
;   programs, removes its files, shortcuts and uninstall entry, and keeps
;   its app data), then the "K2 Daemon" Run value, K2's commands in
;   %LOCALAPPDATA%\K2\bin and its CLI copy go, and the folder when nothing
;   else is in it. The K2 home (%USERPROFILE%\.k2) is never touched: K5's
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
!define K5_OLD_DIR "$LOCALAPPDATA\K2"
!define K5_OLD_UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\K2"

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

; K2's commands in a bin folder: its launchers, and its k5 program's names.
!macro K5_REMOVE_COMMANDS DIR
  Delete "${DIR}\k2.cmd"
  Delete "${DIR}\k5.cmd"
  Delete "${DIR}\k2so.cmd"
  Delete "${DIR}\k2.exe"
  Delete "${DIR}\k5.exe"
  RMDir "${DIR}"
!macroend

!macro K5_KILL_ALL
  ExecShellWait "open" "taskkill.exe" "/F /IM k2.exe /T" SW_HIDE
  ExecShellWait "open" "taskkill.exe" "/F /IM k5.exe /T" SW_HIDE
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
  Delete /REBOOTOK "$INSTDIR\frpc.exe"
  Delete /REBOOTOK "$INSTDIR\k2-export.exe"
  Delete /REBOOTOK "$INSTDIR\k2-deckrender.exe"
  Delete /REBOOTOK "$INSTDIR\k2-scenerender.exe"
  Delete /REBOOTOK "$INSTDIR\k5-cli.exe"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; K5 takes K2's place (never K2's folder as its own).
  StrCmp "${K5_OLD_DIR}" "$INSTDIR" k5_old_done
  StrCpy $0 ""
  ReadRegStr $0 HKCU "${K5_OLD_UNINSTKEY}" "UninstallString"
  StrCmp $0 "" 0 k5_old_run
  IfFileExists "${K5_OLD_DIR}\uninstall.exe" 0 k5_old_left
  StrCpy $0 '"${K5_OLD_DIR}\uninstall.exe"'
  k5_old_run:
  ; In place (_?=), so ExecWait waits for it; silent keeps K2's app data.
  ExecWait '$0 /S _?=${K5_OLD_DIR}'
  Delete "${K5_OLD_DIR}\uninstall.exe"
  k5_old_left:
  DeleteRegValue HKCU "${K5_RUN_KEY}" "${K5_OLD_RUN_VALUE}"
  !insertmacro K5_REMOVE_COMMANDS "${K5_OLD_DIR}\bin"
  RMDir /r "${K5_OLD_DIR}\cli"
  RMDir "${K5_OLD_DIR}"
  StrCpy $R0 "remove"
  StrCpy $R1 "${K5_OLD_DIR}\bin"
  Call k5PathEdit
  k5_old_done:
  ; K5's commands' folder on the user PATH.
  CreateDirectory "$INSTDIR\bin"
  StrCpy $R0 "add"
  StrCpy $R1 "$INSTDIR\bin"
  Call k5PathEdit
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro K5_KILL_ALL
  DeleteRegValue HKCU "${K5_RUN_KEY}" "${K5_RUN_VALUE}"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    Delete "$INSTDIR\k5-cli.exe"
    !insertmacro K5_REMOVE_COMMANDS "$INSTDIR\bin"
    RMDir /r "$INSTDIR\cli"
    StrCpy $R0 "remove"
    StrCpy $R1 "$INSTDIR\bin"
    Call un.k5PathEdit
    RMDir "$INSTDIR"
  ${EndIf}
!macroend
