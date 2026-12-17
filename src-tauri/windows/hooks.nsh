; Apre SpazioLibero appena finita l'installazione o l'aggiornamento.
; Se è già aperto, il programma porta in primo piano la finestra esistente.
!macro NSIS_HOOK_POSTINSTALL
  ${IfNot} ${Silent}
    Exec '"$INSTDIR\${MAINBINARYNAME}.exe"'
  ${EndIf}
!macroend

; Disinstallando, toglie anche la pulizia automatica pianificata.
!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec 'schtasks /Delete /TN "SpazioLibero Pulizia automatica" /F'
  Pop $0
  ; e la voce «Analizza con SpazioLibero» del tasto destro
  DeleteRegKey HKCU "Software\Classes\Directory\shell\SpazioLibero"
  DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\SpazioLibero"
  DeleteRegKey HKCU "Software\Classes\Drive\shell\SpazioLibero"
!macroend
