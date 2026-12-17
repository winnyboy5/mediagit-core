; Puts the install dir (where the bundled `takewhale.exe` lands) at the FRONT of the user PATH,
; so it wins over an older standalone CLI; the uninstaller removes only that entry.
; The edit runs in hidden PowerShell, because NSIS strings cap at 1024 chars and the user PATH can be longer.
; The install dir and the mode reach the script as environment variables (TW_DIR, TW_MODE),
; never inside the script text, so quotes and apostrophes in the path are safe.
; HKCU\Environment\Path keeps its value kind (REG_SZ or REG_EXPAND_SZ) and is read unexpanded.

; Pure part, unit-tested by installer/path-transform.test.ps1 ($$ is NSIS for a literal $):
; drops every segment equal to $d (ignoring case and a trailing backslash), then prepends $d when $m is 'add'.
; Every other segment stays as it was, empty ones included, so uninstall gives back the PATH byte for byte.
!define TW_PS_TRANSFORM "$$l=@(if($$p){$$p -split ';'|?{$$_.TrimEnd('\') -ne $$d}});if($$m -eq 'add'){$$l=@($$d)+$$l};$$n=$$l -join ';'"
; A ';' in the install dir would be read as two PATH entries: refuse (exit 2) before touching anything.
!define TW_PS_GUARD "if($$d.Contains(';')){exit 2}"
!define TW_PS "$$d=$$env:TW_DIR.TrimEnd('\');${TW_PS_GUARD};$$m=$$env:TW_MODE;$$k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$$true);$$p=[string]$$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames);$$t=try{$$k.GetValueKind('Path')}catch{[Microsoft.Win32.RegistryValueKind]::ExpandString};${TW_PS_TRANSFORM};$$k.SetValue('Path',$$n,$$t);$$k.Close()"

!macro TW_EDIT_PATH MODE
  System::Call 'kernel32::SetEnvironmentVariableW(w "TW_DIR", w "$INSTDIR")'
  System::Call 'kernel32::SetEnvironmentVariableW(w "TW_MODE", w "${MODE}")'
  ; The full system path, never a bare name: a PATH or working-folder lookup could run another powershell.exe.
  nsExec::ExecToLog `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "${TW_PS}"`
  Pop $R9
  StrCmp $R9 0 +5
  StrCmp $R9 2 0 +3
    DetailPrint "The install folder contains a semicolon, so PATH was not changed."
    Goto +2
  DetailPrint "Could not update the user PATH (exit $R9); add $INSTDIR to PATH manually."
  System::Call 'user32::SendMessageTimeoutW(i 0xffff, i 0x1A, i 0, w "Environment", i 2, i 5000, *i .R9)'
!macroend

; Runs before the install-dir registry key and the uninstaller are written, so a ';' folder leaves nothing behind
; (a later MSI would otherwise find that remembered folder).
!macro NSIS_HOOK_PREINSTALL
  Push $R8
  Push $R9
  StrLen $R8 $INSTDIR
  tw_semi_loop:
    IntCmp $R8 0 tw_semi_ok
    IntOp $R8 $R8 - 1
    StrCpy $R9 $INSTDIR 1 $R8
    StrCmp $R9 ";" 0 tw_semi_loop
  MessageBox MB_ICONSTOP "Takewhale cannot be installed in a folder whose name contains a semicolon (;)." /SD IDOK
  Abort
  tw_semi_ok:
  Pop $R9
  Pop $R8
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $R9
  !insertmacro TW_EDIT_PATH "add"
  Pop $R9
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  Push $R9
  !insertmacro TW_EDIT_PATH "remove"
  Pop $R9
!macroend
