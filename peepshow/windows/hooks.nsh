; Devil's Peepshow: not running while its files are replaced (and the old Client Tools, which it
; replaces, closed too).
!macro NSIS_HOOK_PREINSTALL
  nsExec::Exec 'taskkill /F /IM "devils-peepshow.exe"'
  Pop $0
  nsExec::Exec 'taskkill /F /IM "devils-rage-client-tools.exe"'
  Pop $0
  nsExec::Exec 'taskkill /F /IM "Devils Rage Client Tools.exe"'
  Pop $0
  Sleep 500
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec 'taskkill /F /IM "devils-peepshow.exe"'
  Pop $0
!macroend

; 8 Dec: a fresh install on its own suggests C:\Devils Rage\Peepshow (beside the app) instead of
; Windows' AppData folder. An install already there keeps its folder, and the app's installer
; names the folder itself (/D).
!define MUI_CUSTOMFUNCTION_GUIINIT PeepshowDefaultDir
Function PeepshowDefaultDir
  StrCmp $INSTDIR "$LOCALAPPDATA\Devils Peepshow" 0 peepshow_dir_done
  IfFileExists "$INSTDIR\uninstall.exe" peepshow_dir_done
  StrCpy $INSTDIR "C:\Devils Rage\Peepshow"
  peepshow_dir_done:
FunctionEnd
