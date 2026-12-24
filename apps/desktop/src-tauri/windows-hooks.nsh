!macro NSIS_HOOK_PREINSTALL
  ; Up to 0.10.3 the background runtime was Node; that version has to stop itself.
  IfFileExists "$INSTDIR\runtime\bin\node.exe" 0 todocue_stop_native
    nsExec::ExecToLog '$\"$INSTDIR\runtime\bin\node.exe$\" $\"$INSTDIR\runtime\packages\cli\dist\index.js$\" windows-integration stop'
    Goto todocue_stop_check
  todocue_stop_native:
  IfFileExists "$INSTDIR\todocue-cli.exe" 0 todocue_stop_done
    nsExec::ExecToLog '$\"$INSTDIR\todocue-cli.exe$\" windows-integration stop'
  todocue_stop_check:
    Pop $0
    StrCmp $0 "0" todocue_stop_done
      Abort "TodoCue background runtime could not stop. Please close it before upgrading."
  todocue_stop_done:
!macroend
!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Classes\AppUserModelId\${BUNDLEID}" "DisplayName" "TodoCue"
  ; No IconUri: the installer ships no image file and an .exe is not a valid toast icon.
  ; Drop the value older builds wrote. TodoCueNotifier re-creates DisplayName if this key is ever missing.
  DeleteRegValue HKCU "Software\Classes\AppUserModelId\${BUNDLEID}" "IconUri"
  WriteRegStr HKCU "Software\Classes\todocue" "" "URL:TodoCue"
  WriteRegStr HKCU "Software\Classes\todocue" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\todocue\shell\open\command" "" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\"'
  ; What the Node runtime left behind. A file an agent still has open goes at a later start of the app.
  IfFileExists "$INSTDIR\runtime\bin\node.exe" 0 todocue_node_gone
    RMDir /r "$INSTDIR\runtime"
  todocue_node_gone:
  nsExec::ExecToLog '$\"$INSTDIR\todocue-cli.exe$\" windows-integration start'
  Pop $0
  StrCmp $0 "0" todocue_start_done
    MessageBox MB_OK|MB_ICONSTOP "TodoCue background runtime could not restart ($0). Your data and recovery settings have been kept. Check its background logs and scheduled task, then retry the installation." /SD IDOK
    SetErrorLevel 1
    Abort
  todocue_start_done:
!macroend
!macro NSIS_HOOK_PREUNINSTALL
  ; Remove only integration. The ~/.todocue database and backups stay intact.
  ; Tauri can invoke the old uninstaller before the new PREINSTALL hook.
  ; /UPDATE and its _?= maintenance invocation preserve directory associations.
  StrCpy $0 "uninstall"
  ${If} $UpdateMode = 1
    StrCpy $0 "stop"
  ${Else}
    ${GetOptions} $CMDLINE "_?=" $1
    ${IfNot} ${Errors}
      StrCpy $0 "stop"
    ${EndIf}
  ${EndIf}
  nsExec::ExecToLog '$\"$INSTDIR\todocue-cli.exe$\" windows-integration $0'
  Pop $0
  StrCmp $0 "0" todocue_uninstall_done
    Abort "TodoCue integration could not be removed. Data has been kept; retry after closing its runtime."
  todocue_uninstall_done:
!macroend
!macro NSIS_HOOK_POSTUNINSTALL
  ReadRegStr $0 HKCU "Software\Classes\AppUserModelId\${BUNDLEID}" "DisplayName"
  StrCmp $0 "TodoCue" 0 todocue_appid_done
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\${BUNDLEID}"
  todocue_appid_done:
  ReadRegStr $0 HKCU "Software\Classes\todocue\shell\open\command" ""
  StrCmp $0 '$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\"' 0 todocue_protocol_done
    DeleteRegKey HKCU "Software\Classes\todocue"
  todocue_protocol_done:
!macroend
