; Installer hooks for the NSIS installer Tauri generates (bundle.windows.nsis.installerHooks).
;
; The installer is per user (no UAC prompt: HID, COM and flashing need no admin rights), so there is nothing to
; set up. Two things are looked after, both copied from Better Cam:
;
; - The app sits in the tray and holds the pad and the COM port, so it has to be closed before the files are
;   removed. This is Tauri's own check (it runs again right after this hook and finds nothing). In silent mode it
;   closes the app, or aborts the uninstall before anything is removed.
; - The autostart plugin writes an enabled/disabled marker for the Run value (Task Manager's Startup tab reads it,
;   HKCU\...\Explorer\StartupApproved\Run), and Tauri removes only the Run value. A marker that stays could keep a
;   later install's autostart switched off (if the user had disabled it there), so it goes too. An update installs
;   again right after and keeps it.

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "${PRODUCTNAME}"
  ${EndIf}
!macroend
