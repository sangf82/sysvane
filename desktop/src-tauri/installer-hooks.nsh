; Hooks for the Tauri NSIS installer (per machine, into Program Files, run with administrator rights).
; PawnIO and OpenRGB are pinned to one release each and checked against SHA-256 before they run or extract.

!define PAWNIO_URL "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe"
!define PAWNIO_SHA256 "1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032"
!define PAWNIO_DIR "$PROGRAMFILES64\PawnIO"

!define OPENRGB_URL "https://codeberg.org/OpenRGB/OpenRGB/releases/download/release_1.1/OpenRGB_1.1_Windows_64_8e16de2.zip"
!define OPENRGB_SHA256 "63291726C6FC84EB479EF2EE752E97E1187F6CE9C49FD27EEE40DED588A8172A"
!define OPENRGB_DIR "$PROGRAMFILES64\OpenRGB"

!macro NSIS_HOOK_PREINSTALL
  ; The core and the window hold their exe files open, so stop them before files are replaced.
  nsExec::Exec 'taskkill /F /IM sysvane-ui.exe'
  nsExec::Exec 'taskkill /F /IM sysvane-core.exe'
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Install PawnIO only when it is missing. An existing copy is left alone and never removed by us.
  IfFileExists "${PAWNIO_DIR}\PawnIOLib.dll" pawnio_done
    DetailPrint "Installing PawnIO (needed for CPU temperature)"
    nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "$$ProgressPreference = 'SilentlyContinue'; Invoke-WebRequest -UseBasicParsing -Uri '${PAWNIO_URL}' -OutFile '$TEMP\PawnIO_setup.exe'"`
    Pop $0
    StrCmp $0 "0" 0 pawnio_failed
    nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "if ((Get-FileHash '$TEMP\PawnIO_setup.exe' -Algorithm SHA256).Hash -ne '${PAWNIO_SHA256}') { exit 2 }"`
    Pop $0
    StrCmp $0 "0" 0 pawnio_failed
    nsExec::ExecToLog '"$TEMP\PawnIO_setup.exe" -install -silent'
    Pop $0
    IfFileExists "${PAWNIO_DIR}\PawnIOLib.dll" 0 pawnio_failed
      WriteRegDWORD HKLM "Software\SysVane" "InstalledPawnIO" 1
      Goto pawnio_cleanup
  pawnio_failed:
    DetailPrint "PawnIO was not installed. CPU temperature stays off until it is."
  pawnio_cleanup:
    Delete "$TEMP\PawnIO_setup.exe"
  pawnio_done:
  ; Install OpenRGB 1.1 only when it is missing. An existing copy is left alone and never removed by us.
  IfFileExists "${OPENRGB_DIR}\OpenRGB.exe" openrgb_done
    DetailPrint "Installing OpenRGB 1.1 (needed for RGB lighting)"
    nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; $$ProgressPreference = 'SilentlyContinue'; Invoke-WebRequest -UseBasicParsing -Uri '${OPENRGB_URL}' -OutFile '$TEMP\OpenRGB.zip'"`
    Pop $0
    StrCmp $0 "0" 0 openrgb_failed
    nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "if ((Get-FileHash '$TEMP\OpenRGB.zip' -Algorithm SHA256).Hash -ne '${OPENRGB_SHA256}') { exit 2 }"`
    Pop $0
    StrCmp $0 "0" 0 openrgb_failed
    nsExec::ExecToLog `powershell -NoProfile -ExecutionPolicy Bypass -Command "Add-Type -AssemblyName System.IO.Compression.FileSystem; if (Test-Path '$TEMP\OpenRGB_extract') { Remove-Item -Recurse -Force '$TEMP\OpenRGB_extract' }; [System.IO.Compression.ZipFile]::ExtractToDirectory('$TEMP\OpenRGB.zip', '$TEMP\OpenRGB_extract'); $$exe = Get-ChildItem '$TEMP\OpenRGB_extract' -Recurse -Filter 'OpenRGB.exe' | Select-Object -First 1; if (-not $$exe) { exit 3 }; New-Item -ItemType Directory -Force -Path '${OPENRGB_DIR}' | Out-Null; Copy-Item -Path (Join-Path $$exe.DirectoryName '*') -Destination '${OPENRGB_DIR}' -Recurse -Force"`
    Pop $0
    StrCmp $0 "0" 0 openrgb_failed
    IfFileExists "${OPENRGB_DIR}\OpenRGB.exe" 0 openrgb_failed
      WriteRegDWORD HKLM "Software\SysVane" "InstalledOpenRGB" 1
      Goto openrgb_cleanup
  openrgb_failed:
    DetailPrint "OpenRGB was not installed. RGB lighting stays unavailable until it is."
  openrgb_cleanup:
    Delete "$TEMP\OpenRGB.zip"
    RMDir /r "$TEMP\OpenRGB_extract"
  openrgb_done:
  ; The scheduled task starts the core with administrator rights. Existing autostart state is kept.
  nsExec::ExecToLog '"$INSTDIR\sysvane-core.exe" --register-task'
  Pop $0
  ${If} $0 = 2
    MessageBox MB_OK|MB_ICONEXCLAMATION "SysVane could not register its elevated task because $%ProgramData%\SysVane could not be secured or moved aside automatically.$\r$\n$\r$\nClose any program using that folder, back it up or rename it once as administrator, then run the installer again." /SD IDOK
  ${ElseIf} $0 = 3
    MessageBox MB_OK|MB_ICONEXCLAMATION "SysVane could not register its elevated task because sysvane-core.exe is not inside a trusted Program Files folder.$\r$\n$\r$\nInstall SysVane to the default Program Files folder and try again." /SD IDOK
  ${ElseIf} $0 != 0
    MessageBox MB_OK|MB_ICONEXCLAMATION "SysVane could not register its elevated task (exit code $0).$\r$\n$\r$\nYou can still open SysVane and retry from the banner, or reinstall SysVane." /SD IDOK
  ${EndIf}
  ; An update (the UI passes /UPDATE) brings the core back; a fresh install leaves it to the user.
  ${If} $UpdateMode = 1
    nsExec::Exec 'schtasks /run /tn "SysVane Core"'
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec 'taskkill /F /IM sysvane-ui.exe'
  nsExec::Exec 'taskkill /F /IM sysvane-core.exe'
  nsExec::ExecToLog '"$INSTDIR\sysvane-core.exe" --unregister-task'
  Pop $0
  ; Remove PawnIO only if this installer put it there.
  ReadRegDWORD $1 HKLM "Software\SysVane" "InstalledPawnIO"
  StrCmp $1 "1" 0 +3
    IfFileExists "${PAWNIO_DIR}\uninstall.exe" 0 +2
      nsExec::ExecToLog '"${PAWNIO_DIR}\uninstall.exe" -uninstall -silent'
  ; Remove OpenRGB only if this installer put it there.
  ReadRegDWORD $1 HKLM "Software\SysVane" "InstalledOpenRGB"
  StrCmp $1 "1" 0 +3
    IfFileExists "${OPENRGB_DIR}\OpenRGB.exe" 0 +2
      RMDir /r "${OPENRGB_DIR}"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKLM "Software\SysVane"
  MessageBox MB_YESNO|MB_ICONQUESTION "Also delete SysVane settings and logs?$\r$\n(Any $%ProgramData%\SysVane.untrusted-* backup folders are kept.)" /SD IDNO IDNO +3
    RMDir /r "$%ProgramData%\SysVane"
    RMDir /r "$LOCALAPPDATA\com.sysvane.app"
!macroend
