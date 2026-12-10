; Restore the previous URL handler before deleting our executable.
; An update keeps the same installed executable path and must retain the opt-in.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ; The MSIX Claude Desktop launch interception points at this executable.
    ; Remove it before deleting the executable, or Claude Desktop can no longer start from the Start menu.
    ExecWait '"$INSTDIR\qb-gate.exe" --msix-desktop-unhook'
    ; The system-level lock is a Windows App Control policy that blocks Anthropic-signed programs.
    ; Remove it before uninstalling, or Claude can never start again (it asks for administrator rights).
    ExecWait '"$INSTDIR\qb-gate.exe" --system-lock off'
    ; Inspect names so an empty or wrong-type backup still reaches Rust validation.
    StrCpy $2 0
    StrCpy $3 0
    ${Do}
      ClearErrors
      EnumRegValue $1 HKCU "Software\QB Gate\DeepLinkCompatibility" $2
      ${If} ${Errors}
        ${ExitDo}
      ${EndIf}
      ${If} $1 == "ccswitch-backup"
        StrCpy $3 1
        ${ExitDo}
      ${EndIf}
      IntOp $2 $2 + 1
    ${Loop}
    ${If} $3 = 1
      ClearErrors
      ExecWait '"$INSTDIR\qb-gate.exe" --restore-ccswitch-handler' $0
      ${IfThen} ${Errors} ${|} StrCpy $0 1 ${|}
      ${If} $0 <> 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "Unable to restore the previous CC Switch URL handler. Open QB Gate and turn off web import compatibility before uninstalling."
        Abort
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend
