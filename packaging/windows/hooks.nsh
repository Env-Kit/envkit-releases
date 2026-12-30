; EnvKit installer hooks (Tauri NSIS `installerHooks`). They do what the Electron app's installer did.
; (Our release scripts still replace @CODESIGN_CER@; since 1.0.2 nothing here uses it.)
;
; Since 0.34 this installer IS EnvKit's: productName "EnvKit", per machine,
; into the folder the Electron EnvKit uses ($PROGRAMFILES64\EnvKit, or wherever that one was put).
; It is run three ways:
;   1. by the Electron app's electron-updater, as `EnvKit-Setup-<ver>.exe --updated /S [--force-run]`
;      (elevated through elevate.exe; `/D=<dir>` only when an install directory is configured);
;   2. by hand, on a machine with or without an Electron EnvKit;
;   3. by this app's own updater (tauri-plugin-updater: `/P /R /UPDATE`), over a Rust install.
;
; Over an Electron install (cases 1 and 2), NSIS_HOOK_PREINSTALL:
;   - installs into the Electron install's folder when that is not the default one (the same
;     install, not a second one), unless `/D=` or an earlier Rust install chose the folder;
;   - waits for EnvKit.exe to finish its own shutdown (clean database stops), then ends what is
;     left in the install folder, as envkitWaitForAppExit / envkitKillHelpers do (the services it
;     left running as administrator are ended in POSTINSTALL by the helper, EnvKitStopLeftovers,
;     and the data folder's rights repaired, EnvKitRepairDataDir);
;   - keeps `datadir.txt` (the Electron installer's "Data directory" choice, which a per-machine
;     install may have recorded only there; the Rust app reads it too: envkit-core data_dir.rs);
;   - removes the Electron files with the Electron install's OWN uninstaller, exactly as the
;     Electron installer's update path does (its EnvKitOldUninstallFallback):
;     `/S /KEEP_APP_DATA /allusers --updated _?=$INSTDIR`. `--updated` is what makes that
;     uninstaller skip everything a real uninstall does (the data-folder prompt, removing the
;     local CA, the code-signing trust, the Defender exclusion): it is NEVER run without it;
;   - then removes what can be left (a blocked uninstaller: Controlled Folder Access) by an
;     explicit list of Electron's own files, and Electron's uninstall entries, so Apps & features
;     shows ONE EnvKit. Never a recursive delete of the install folder, never the data folder.
; NSIS_HOOK_POSTINSTALL starts the app again when the caller asked for it with `--force-run`
; (electron-updater's isForceRunAfter; the Tauri template only knows its own `/R`).
;
; What the Electron installer does and this one does NOT:
;  - trust EnvKit's self-signed code-signing cert ("EnvKit (Self-Signed)") in the machine Root
;    store (customInstall, certutil -addstore -f Root). Builds up to 1.0.1 imported it too; since
;    1.0.2 nothing does (EnvKitRemoveCodeSignTrust). Nothing in this app needs it: every program
;    it installs is Certum-signed, its updater checks minisign signatures (envkit-core updates.rs),
;    and Switch back accepts the classic installer's signature by thumbprint without the import
;    (switch_back.rs authenticode_ok; the classic installer imports it again when it runs). The
;    move FROM classic doesn't need it from this installer either: classic's electron-updater
;    checks the self-signed `-from-classic` exe BEFORE starting it, against the trust classic's
;    own installer added; once this installer runs, classic is gone. A root CA added by an
;    installer could vouch for any program or site the holder of its key signs, which is why
;    it goes;
;  - the Defender exclusion: Electron excluded its ~220 MB exe's folder so a real-time scan
;    did not hold the new exe at first launch; this app is small and signed, and an exclusion
;    reads as weakening the user's antivirus. An install removes the one classic EnvKit or an
;    older build of this app added (same command as the uninstall below);
;  - on a REAL uninstall only (never an update pass, never the switch back to classic EnvKit,
;    which runs this uninstaller with /UPDATE): removes the exclusion again, and the local CA.
; Where it differs on purpose:
;  - the code-signing cert an earlier EnvKit installer trusted is removed on install/update, by
;    thumbprint only (never by subject, never another certificate), see EnvKitRemoveCodeSignTrust;
;  - there is no data-folder page and no install-source marker: the data folder is the one the
;    Electron app used (the pointer, datadir.txt) or the default, and moves in Settings;
;  - a real uninstall never offers to delete the data folder (Electron's un.EnvKitDeleteDataDir):
;    it stays, as with Electron's default answer.
; Processes: envkitd (and the CLI, the MCP server, the elevated helper) run from $INSTDIR and outlive
; the window, so they would lock their files. Before files are replaced or removed they are ended,
; by name AND only when their image is under $INSTDIR (never an EnvKit installed elsewhere).
; envkitd keeps its services in kill-on-close job objects, so they end with it.
; So envkitd is asked to stop them first, and one that still has a database running is left alone
; (EnvKitStopOwnProcesses).

!define ENVKIT_CODESIGN_THUMB "61415C1558382E34E8FD57578C2327A1569BE73D"
!define ENVKIT_STATE_KEY "Software\EnvKit\Setup"
; electron-builder's keys for appId com.envkit.app (UUID v5 of the appId):
; the uninstall entry (with and without braces, as its templates read both) and the install key.
!define ENVKIT_ELECTRON_GUID "195c0717-353d-58ce-b1bd-76d44744cd20"
!define ENVKIT_ELECTRON_UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\${ENVKIT_ELECTRON_GUID}"
!define ENVKIT_ELECTRON_UNINST_2 "Software\Microsoft\Windows\CurrentVersion\Uninstall\{${ENVKIT_ELECTRON_GUID}}"
!define ENVKIT_ELECTRON_INSTKEY "Software\${ENVKIT_ELECTRON_GUID}"
!define ENVKIT_ELECTRON_EXE "EnvKit.exe"

; This build's processes and the Electron app's (EnvKit.exe also runs its helper, its MCP sidecar
; and the `envkit` CLI; elevate.exe is its elevation shim), when their image is under $INSTDIR.
; EnvKit.exe is the window of BOTH apps; envkit-shell.exe is the window of test builds made before
; the window had that name.
;
; envkitd owns the databases: ended by force, its job objects take MariaDB / MySQL and PostgreSQL
; with it (a hard kill, crash recovery on the next start). So it is asked to stop, as the window and
; Tray > Quit ask it (`daemon.stop` on its named pipe, understood by every 1.x version), and
; gets ENVKIT_ENGINE_WAIT half seconds. It stops its services itself, each with its own limit, 60 s in all.
; An update started in the app finds it stopped already, or stopping: then its pipe is
; gone and there is only the wait.
; The window, the CLI and the MCP server are ended first: each of them starts a new envkitd when it
; finds none. They hold no data.
; A database that still runs after the wait is never ended here: the engine could not be asked (it
; runs as another Windows user than this installer) or hangs. The run stops before any file is
; changed, with Retry, or with an exit code that is not 0 when silent.
!ifndef ENVKIT_ENGINE_WAIT
  !define ENVKIT_ENGINE_WAIT 180
!endif
; envkit-core paths.rs DataDir::socket. The test names its own engine's pipe here.
!ifndef ENVKIT_ENGINE_PIPES
  !define ENVKIT_ENGINE_PIPES "envkitd-*"
!endif
!define ENVKIT_STILL_RUNNING "EnvKit's databases are still running. Ending them by force could damage their data, so nothing was changed."

; $R8 = 1 while an envkitd.exe of $INSTDIR runs: Windows lets nobody write to a running program's
; file. Another reason it can't be opened counts as running too, and costs only the wait.
!macro EnvKitEngineRuns
  StrCpy $R8 0
  ${If} ${FileExists} "$INSTDIR\envkitd.exe"
    ClearErrors
    FileOpen $0 "$INSTDIR\envkitd.exe" a
    ${If} ${Errors}
      StrCpy $R8 1
    ${Else}
      FileClose $0
    ${EndIf}
    ClearErrors
  ${EndIf}
!macroend

; Sends `daemon.stop` to the envkitd.exe of $INSTDIR, and to no other: Windows says which process
; serves a pipe. The pipe is opened as anonymous (SECURITY_SQOS_PRESENT), so a program that took such
; a name can't use this installer's administrator rights. An engine that is already stopping has
; no free pipe left. The answer comes at once; it is waited for up to 2 s.
!macro EnvKitAskEngine
  FindFirst $0 $1 "\\.\pipe\${ENVKIT_ENGINE_PIPES}"
  ${DoWhile} $1 != ""
    System::Call 'kernel32::CreateFile(t "\\.\pipe\$1", i 0xC0000000, i 0, p 0, i 3, i 0x00100000, p 0) p .r2'
    ${If} $2 P<> -1
      StrCpy $6 ""
      System::Call 'kernel32::GetNamedPipeServerProcessId(p r2, *i .r3) i .r4'
      ${If} $4 <> 0
        ; PROCESS_QUERY_LIMITED_INFORMATION
        System::Call 'kernel32::OpenProcess(i 0x1000, i 0, i r3) p .r5'
        ${If} $5 P<> 0
          System::Call 'kernel32::QueryFullProcessImageName(p r5, i 0, t .r6, *i ${NSIS_MAX_STRLEN})'
          System::Call 'kernel32::CloseHandle(p r5)'
        ${EndIf}
      ${EndIf}
      ${If} $6 == "$INSTDIR\envkitd.exe"
        FileWrite $2 '{"jsonrpc":"2.0","id":1,"method":"daemon.stop"}$\n'
        ${For} $3 1 20
          System::Call 'kernel32::PeekNamedPipe(p r2, p 0, i 0, p 0, *i .r5, p 0) i .r4'
          ${If} $4 = 0
          ${OrIf} $5 <> 0
            ${ExitFor}
          ${EndIf}
          Sleep 100
        ${Next}
      ${EndIf}
      FileClose $2
    ${EndIf}
    FindNext $0 $1
  ${Loop}
  FindClose $0
  ClearErrors
!macroend

; $R9 = "0" when nothing of $INSTDIR runs any more, or something else while a database does (or it
; is not known whether one does). A script here has at most 1023 characters (NSIS_MAX_STRLEN).
!macro EnvKitTryStop
  System::Call 'kernel32::SetEnvironmentVariable(t "ENVKIT_INSTALLER_INSTDIR", t "$INSTDIR")'
  !insertmacro EnvKitEngineRuns
  ${If} $R8 = 1
    DetailPrint "Asking EnvKit to stop its services and databases (this can take a minute)..."
    nsExec::Exec /TIMEOUT=60000 `powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -Command "$$d = $$env:ENVKIT_INSTALLER_INSTDIR.TrimEnd('\') + '\'; $$names = @('envkit.exe','envkit-shell.exe','envkit-cli.exe','envkit-mcp.exe'); Get-CimInstance Win32_Process | Where-Object { $$_.ExecutablePath -and $$_.ExecutablePath.StartsWith($$d, 'OrdinalIgnoreCase') -and ($$names -contains $$_.Name) } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force -ErrorAction SilentlyContinue }"`
    Pop $R9
    StrCpy $R7 0
    ${Do}
      ; Every 5 s: an engine that was just starting, or that an AI client started again, hears it too.
      IntOp $R6 $R7 % 10
      ${If} $R6 = 0
        !insertmacro EnvKitAskEngine
      ${EndIf}
      Sleep 500
      IntOp $R7 $R7 + 1
      !insertmacro EnvKitEngineRuns
      ${If} $R8 = 0
      ${OrIf} $R7 >= ${ENVKIT_ENGINE_WAIT}
        ${ExitDo}
      ${EndIf}
    ${Loop}
  ${EndIf}
  ; Ends what is left, unless a database runs below an engine of $INSTDIR: then nothing (3).
  ; MongoDB and Redis don't count: on Windows the engine stops them by ending them too.
  nsExec::Exec /TIMEOUT=60000 `powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -Command "try { $$d = $$env:ENVKIT_INSTALLER_INSTDIR.TrimEnd('\') + '\'; $$names = @('envkit.exe','envkit-shell.exe','envkitd.exe','envkit-cli.exe','envkit-mcp.exe','envkit-helper.exe','elevate.exe'); $$all = @(Get-CimInstance Win32_Process -ErrorAction Stop); $$own = @($$all | Where-Object { $$_.ExecutablePath -and $$_.ExecutablePath.StartsWith($$d, 'OrdinalIgnoreCase') -and ($$names -contains $$_.Name) }); $$tree = @($$own | Where-Object { $$_.Name -eq 'envkitd.exe' }); for ($$i = 0; $$i -lt $$tree.Count; $$i++) { $$p = $$tree[$$i]; if (@('mysqld.exe','mariadbd.exe','postgres.exe') -contains $$p.Name) { exit 3 }; $$tree += @($$all | Where-Object { $$_.ParentProcessId -eq $$p.ProcessId -and $$_.CreationDate -ge $$p.CreationDate }) }; $$own | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force -ErrorAction SilentlyContinue }; Start-Sleep -Milliseconds 500; exit 0 } catch { exit 4 }"`
  Pop $R9
  ; The script itself failed, but no engine runs: nothing there could hold a database.
  ${If} $R8 = 0
  ${AndIf} $R9 != "3"
    StrCpy $R9 "0"
  ${EndIf}
!macroend

; For a section, before it changes any file.
!macro EnvKitStopOwnProcesses
  ${Do}
    !insertmacro EnvKitTryStop
    ${If} $R9 == "0"
      ${ExitDo}
    ${EndIf}
    DetailPrint "${ENVKIT_STILL_RUNNING}"
    ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${ENVKIT_STILL_RUNNING}$\r$\n$\r$\nOpen EnvKit, choose Quit in its tray menu, then click Retry." /SD IDCANCEL IDCANCEL`
      ${IfNot} ${Silent}
        ; What the reinstall page takes for "cancelled". A silent run ends with NSIS's own 2.
        SetErrorLevel 1
      ${EndIf}
      Abort "${ENVKIT_STILL_RUNNING}"
    ${EndIf}
  ${Loop}
!macroend

; The first page's Next. The page after it can run the INSTALLED version's uninstaller ("Uninstall
; before installing", its default for an upgrade), and the ones up to 1.0.17 end a running engine by
; force after a minute. So a running EnvKit is stopped here, with the user's yes.
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE EnvKitLeaveWelcome
Function EnvKitLeaveWelcome
  ${Do}
    !insertmacro EnvKitEngineRuns
    ${If} $R8 = 0
      ${ExitDo}
    ${EndIf}
    ${If} ${Cmd} `MessageBox MB_OKCANCEL|MB_ICONINFORMATION "EnvKit is running. Setup closes it now and stops its services and databases, which can take a minute." IDCANCEL`
      Abort
    ${EndIf}
    Banner::show /set 76 "Its services and databases are shutting down..." "Stopping EnvKit"
    !insertmacro EnvKitTryStop
    Banner::destroy
    ${If} $R9 == "0"
      ${ExitDo}
    ${EndIf}
    MessageBox MB_OK|MB_ICONEXCLAMATION "${ENVKIT_STILL_RUNNING}$\r$\n$\r$\nOpen EnvKit, choose Quit in its tray menu, then try again."
    Abort
  ${Loop}
FunctionEnd

; 1 when this run replaced a classic (Electron) install: POSTINSTALL then also repairs the data
; folder's rights (the classic app created it as administrator).
Var EnvKitReplacedClassic
; 1 when this install sits next to a classic EnvKit that stays installed (ENVKIT_INSTALLER_SIDE_BY_SIDE,
; or Electron registered in another folder that still has it: a /D= test install). The data
; folders and services then belong to that install: the leftover sweep and the repair are skipped.
Var EnvKitSideBySide

; Services an earlier EnvKit left running as administrator. The classic app ran elevated on
; Windows, so its nginx, PHP, MariaDB/MySQL, PostgreSQL, Redis, ... ran elevated too, and any of
; them that outlived it (a crash, a forced end, an update that did not stop them) holds its port:
; the new app (not elevated) can neither end nor inspect them, and its start fails ("port 10080 is
; in use by pid 55144", 2026-11-15). This installer is elevated, so the helper it just installed
; ends them: only processes whose image is in a data folder's `services` folder (datadir.txt
; here, the user's pointer, %LOCALAPPDATA%\envkit, %ProgramData%\envkit), databases with their
; own clean shutdown (MariaDB/MySQL's shutdown event, PostgreSQL's pg_ctl stop -m fast) and never
; killed (envkit-helper leftovers.rs). Run on every install: a Rust update finds them too. Never
; next to a classic EnvKit that stays installed: its services are not leftovers.
!macro EnvKitStopLeftovers
  ${If} ${FileExists} "$INSTDIR\envkit-helper.exe"
  ${AndIf} $EnvKitSideBySide != 1
    DetailPrint "Stopping services an earlier EnvKit left running..."
    ${If} $EnvKitReplacedClassic == 1
      nsExec::ExecToLog '"$INSTDIR\envkit-helper.exe" stop-leftovers --defaults'
    ${Else}
      ; An update over the new app: its own services run as the user and its daemon takes them
      ; back; only what an earlier classic left running as administrator goes.
      nsExec::ExecToLog '"$INSTDIR\envkit-helper.exe" stop-leftovers --defaults --elevated-only'
    ${EndIf}
    Pop $R9
  ${EndIf}
!macroend

; A data folder the classic app created as administrator (C:\ProgramData\envkit, its installer's
; default for a new install) lets the user add files but not change the ones it wrote, and the new
; app, which runs as the user, could not start on it. And a folder under C:\ProgramData inherits
; "Users: read, create files" from it, so every local account could read the CA key, the MCP
; token and the database passwords in it and add programs under services\.
; The default data folders outside the user profiles become private to the user at the desktop:
; full control for that user, SYSTEM and Administrators, nothing inherited (envkit-helper
; repair-data-dir --defaults; it follows no junction and checks the folder's owner). One inside
; a profile is the user's already. When this run replaced a classic install, and once on a later
; update, marked under ${ENVKIT_STATE_KEY}: "2" since the folder is made private ("1" was the
; earlier repair, which only added modify rights, so those installs run it once more).
!macro EnvKitRepairDataDir
  ReadRegStr $R8 HKLM "${ENVKIT_STATE_KEY}" "DataDirRepaired"
  ${If} ${FileExists} "$INSTDIR\envkit-helper.exe"
  ${AndIf} $EnvKitSideBySide != 1
  ${If} $EnvKitReplacedClassic == 1
  ${OrIf} $R8 != "2"
    DetailPrint "Making the EnvKit data folder private to you..."
    nsExec::ExecToLog '"$INSTDIR\envkit-helper.exe" repair-data-dir --defaults'
    Pop $R9
    ${If} $R9 == 0
      WriteRegStr HKLM "${ENVKIT_STATE_KEY}" "DataDirRepaired" "2"
    ${EndIf}
  ${EndIf}
  ${EndIf}
!macroend

; The "why did you uninstall?" page (envkit.net/goodbye, the reason + optional note go to our
; statistics server). A real, interactive uninstall
; only (POSTUNINSTALL's branch, and never with /S: winget, Chocolatey, scripts), and never when the
; user turned usage data off: ENVKIT_NO_TELEMETRY=1, or `[general] telemetry = false` in the data
; folder's config.toml, found as the app finds it (ENVKIT_DATA_DIR, the user's envkit.datadir
; pointer, this install's datadir.txt, %LOCALAPPDATA%\envkit; envkit-core data_dir.rs). Runs before
; datadir.txt is deleted. A config that can't be read counts as on, as in the app (telemetry.rs).
; Opened through explorer.exe so the browser starts as the signed-in user, not elevated like this
; uninstaller. Nothing waits for it, and a failure changes nothing about the uninstall.
!macro EnvKitGoodbyePage
  ${IfNot} ${Silent}
    System::Call 'kernel32::SetEnvironmentVariable(t "ENVKIT_INSTALLER_INSTDIR", t "$INSTDIR")'
    nsExec::Exec `powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -Command "if ($$env:ENVKIT_NO_TELEMETRY -eq '1') { exit 1 }; $$d = $$env:ENVKIT_DATA_DIR; $$p = Join-Path $$env:LOCALAPPDATA 'envkit.datadir'; if (-not $$d -and (Test-Path -LiteralPath $$p)) { $$d = ([IO.File]::ReadAllText($$p)).Trim() }; $$t = Join-Path $$env:ENVKIT_INSTALLER_INSTDIR 'datadir.txt'; if (-not $$d -and (Test-Path -LiteralPath $$t)) { $$d = ([IO.File]::ReadAllText($$t)).Trim() }; if (-not $$d) { $$d = Join-Path $$env:LOCALAPPDATA 'envkit' }; $$c = Join-Path $$d 'config.toml'; $$s = ''; if (Test-Path -LiteralPath $$c) { foreach ($$l in [IO.File]::ReadAllLines($$c)) { if ($$l -match '^\s*\[') { $$s = $$l.Trim() } elseif ($$s -eq '[general]' -and $$l -match '^\s*telemetry\s*=\s*false\s*(#.*)?$$') { exit 1 } } }; exit 0"`
    Pop $R9
    ${If} $R9 == 0
      Exec '"$WINDIR\explorer.exe" "https://envkit.net/goodbye?os=windows&v=${VERSION}"'
    ${EndIf}
    ClearErrors
  ${EndIf}
!macroend

; $R1 = the Electron install's folder from its install key (HKLM then HKCU, 64- then 32-bit
; view; electron-builder writes InstallLocation without quotes), or "".
!macro EnvKitElectronLocation
  StrCpy $R1 ""
  SetRegView 64
  ReadRegStr $R1 HKLM "${ENVKIT_ELECTRON_INSTKEY}" "InstallLocation"
  ${If} $R1 == ""
    ReadRegStr $R1 HKCU "${ENVKIT_ELECTRON_INSTKEY}" "InstallLocation"
  ${EndIf}
  SetRegView 32
  ${If} $R1 == ""
    ReadRegStr $R1 HKLM "${ENVKIT_ELECTRON_INSTKEY}" "InstallLocation"
  ${EndIf}
  ${If} $R1 == ""
    ReadRegStr $R1 HKCU "${ENVKIT_ELECTRON_INSTKEY}" "InstallLocation"
  ${EndIf}
  ; Back to the view the Tauri template works in (utils.nsh SetContext: 64-bit for an x64 app).
  !insertmacro SetContext
!macroend

; $R6 = an Electron EnvKit's UninstallString when one is still installed on this machine (any hive,
; either view), or "".
!macro EnvKitElectronInstalled
  StrCpy $R6 ""
  SetRegView 64
  ReadRegStr $R6 HKLM "${ENVKIT_ELECTRON_UNINST}" "UninstallString"
  ${If} $R6 == ""
    ReadRegStr $R6 HKLM "${ENVKIT_ELECTRON_UNINST_2}" "UninstallString"
  ${EndIf}
  ${If} $R6 == ""
    ReadRegStr $R6 HKCU "${ENVKIT_ELECTRON_UNINST}" "UninstallString"
  ${EndIf}
  ${If} $R6 == ""
    ReadRegStr $R6 HKCU "${ENVKIT_ELECTRON_UNINST_2}" "UninstallString"
  ${EndIf}
  SetRegView 32
  ${If} $R6 == ""
    ReadRegStr $R6 HKLM "${ENVKIT_ELECTRON_UNINST}" "UninstallString"
  ${EndIf}
  ${If} $R6 == ""
    ReadRegStr $R6 HKLM "${ENVKIT_ELECTRON_UNINST_2}" "UninstallString"
  ${EndIf}
  ${If} $R6 == ""
    ReadRegStr $R6 HKCU "${ENVKIT_ELECTRON_UNINST}" "UninstallString"
  ${EndIf}
  ${If} $R6 == ""
    ReadRegStr $R6 HKCU "${ENVKIT_ELECTRON_UNINST_2}" "UninstallString"
  ${EndIf}
  !insertmacro SetContext
!macroend

!macro EnvKitDeleteElectronKeys
  DeleteRegKey HKLM "${ENVKIT_ELECTRON_UNINST}"
  DeleteRegKey HKLM "${ENVKIT_ELECTRON_UNINST_2}"
  DeleteRegKey HKLM "${ENVKIT_ELECTRON_INSTKEY}"
  DeleteRegKey HKCU "${ENVKIT_ELECTRON_UNINST}"
  DeleteRegKey HKCU "${ENVKIT_ELECTRON_UNINST_2}"
  DeleteRegKey HKCU "${ENVKIT_ELECTRON_INSTKEY}"
!macroend

; The Electron app's own payload, by name (electron-builder's win-unpacked layout for EnvKit).
; Only reached for what its uninstaller left behind.
!macro EnvKitDeleteElectronFiles
  ; EnvKit.exe too: it is the name of this build's window, which the Install section writes
  ; right after this hook.
  Delete "$INSTDIR\${ENVKIT_ELECTRON_EXE}"
  Delete "$INSTDIR\Uninstall EnvKit.exe"
  Delete "$INSTDIR\uninstallerIcon.ico"
  Delete "$INSTDIR\install-source.txt"
  Delete "$INSTDIR\chrome_100_percent.pak"
  Delete "$INSTDIR\chrome_200_percent.pak"
  Delete "$INSTDIR\resources.pak"
  Delete "$INSTDIR\icudtl.dat"
  Delete "$INSTDIR\snapshot_blob.bin"
  Delete "$INSTDIR\v8_context_snapshot.bin"
  Delete "$INSTDIR\ffmpeg.dll"
  Delete "$INSTDIR\d3dcompiler_47.dll"
  Delete "$INSTDIR\dxcompiler.dll"
  Delete "$INSTDIR\dxil.dll"
  Delete "$INSTDIR\libEGL.dll"
  Delete "$INSTDIR\libGLESv2.dll"
  Delete "$INSTDIR\vk_swiftshader.dll"
  Delete "$INSTDIR\vk_swiftshader_icd.json"
  Delete "$INSTDIR\vulkan-1.dll"
  Delete "$INSTDIR\LICENSE.electron.txt"
  Delete "$INSTDIR\LICENSES.chromium.html"
  RMDir /r "$INSTDIR\locales"
  RMDir /r "$INSTDIR\resources"
!macroend

; Removes "EnvKit (Self-Signed)", EnvKit's own code-signing cert (thumbprint
; ENVKIT_CODESIGN_THUMB), from the machine Root store when an earlier EnvKit installer put it there:
;   - CodeSignCertAdded "1": an installer of this app (up to 1.0.1) added it;
;   - "0": it was already there when that installer first ran, i.e. classic EnvKit's installer
;     added it (classic records nothing; its own uninstaller removes it on a real uninstall);
;   - this run replaced a classic install ($EnvKitReplacedClassic): classic's installer added it.
; Only ever by thumbprint (ENVKIT_CODESIGN_THUMB), never by subject: no other certificate is
; touched, nor the user's own Root store. Never while a classic EnvKit stays installed on this
; machine (a side-by-side or /D= install next to it): classic's updater still needs it.
; A fresh install with nothing recorded leaves the store alone.
!macro EnvKitRemoveCodeSignTrust
  ${If} $EnvKitSideBySide != 1
    !insertmacro EnvKitElectronInstalled
    ${If} $R6 == ""
      ReadRegStr $R8 HKLM "${ENVKIT_STATE_KEY}" "CodeSignCertAdded"
      ${If} $R8 == "1"
      ${OrIf} $R8 == "0"
      ${OrIf} $EnvKitReplacedClassic == 1
        DetailPrint "Removing the EnvKit (Self-Signed) certificate an earlier EnvKit trusted..."
        nsExec::ExecToLog 'certutil.exe -delstore Root ${ENVKIT_CODESIGN_THUMB}'
        Pop $R9
      ${EndIf}
      DeleteRegValue HKLM "${ENVKIT_STATE_KEY}" "CodeSignCertAdded"
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; These hooks replace, stop and clean up the installed EnvKit: the official installer's only.
  !if "${PRODUCTNAME}" != "EnvKit"
    !error "hooks.nsh is for the official EnvKit installer. An EnvKit Dev installer must not use it: it would stop and replace an installed EnvKit."
  !endif
  ; The same install, not a second one: an Electron EnvKit in another folder is replaced there.
  ; Only when nothing else chose the folder: $INSTDIR is still the default (no /D=, no directory
  ; page change) and no Rust install recorded its own location. ENVKIT_INSTALLER_SIDE_BY_SIDE=1 in
  ; the installer's environment keeps it where it was told (a test install next to a real EnvKit).
  !insertmacro EnvKitElectronLocation
  StrCpy $EnvKitSideBySide 0
  ${If} $R1 != ""
  ${AndIf} $R1 != $INSTDIR
  ${AndIf} ${FileExists} "$R1\resources\app.asar"
  ${AndIfNot} $INSTDIR == "$PROGRAMFILES64\${PRODUCTNAME}"
  ${AndIfNot} $INSTDIR == "$PROGRAMFILES\${PRODUCTNAME}"
    ; Told where to go (/D=) while a classic EnvKit stays installed elsewhere (the default
    ; folders are moved to the classic one below).
    StrCpy $EnvKitSideBySide 1
  ${EndIf}
  ReadEnvStr $R2 "ENVKIT_INSTALLER_SIDE_BY_SIDE"
  ${If} $R2 == "1"
    StrCpy $R1 ""
    StrCpy $EnvKitSideBySide 1
  ${EndIf}
  ReadRegStr $R2 SHCTX "${MANUPRODUCTKEY}" ""
  ${If} $R1 != ""
  ${AndIf} $R2 == ""
  ${AndIf} $R1 != $INSTDIR
  ${AndIf} ${FileExists} "$R1\resources\app.asar"
    ${If} $INSTDIR == "$PROGRAMFILES64\${PRODUCTNAME}"
    ${OrIf} $INSTDIR == "$PROGRAMFILES\${PRODUCTNAME}"
      StrCpy $R2 $INSTDIR
      StrCpy $INSTDIR $R1
      ; The Install section already created the default folder (SetOutPath); it is empty.
      SetOutPath $INSTDIR
      RMDir "$R2"
    ${EndIf}
  ${EndIf}

  ; resources\app.asar is what tells the Electron app apart: its EnvKit.exe has the same name as
  ; this build's window, so the exe name proves nothing.
  ${If} ${FileExists} "$INSTDIR\resources\app.asar"
    DetailPrint "Replacing the classic EnvKit in $INSTDIR (your data folder is not touched)..."
    ; envkitWaitForAppExit: the app that started this update finishes its own shutdown first
    ; (clean MySQL/PostgreSQL stops); after ~15 s whatever is left is ended below.
    StrCpy $R8 0
    envkitWaitForElectron:
      nsExec::Exec `"$SYSDIR\cmd.exe" /C tasklist /FI "IMAGENAME eq ${ENVKIT_ELECTRON_EXE}" /FO CSV /NH | "$SYSDIR\findstr.exe" /B /I /C:"\"${ENVKIT_ELECTRON_EXE}\""`
      Pop $R9
      ${If} $R9 == 0
      ${AndIf} $R8 < 15
        IntOp $R8 $R8 + 1
        Sleep 1000
        Goto envkitWaitForElectron
      ${EndIf}
    !insertmacro EnvKitStopOwnProcesses
    StrCpy $EnvKitReplacedClassic 1
    Sleep 1000

    ; datadir.txt survives (the uninstaller clears the folder).
    InitPluginsDir
    Delete "$PLUGINSDIR\datadir.txt"
    ${If} ${FileExists} "$INSTDIR\datadir.txt"
      CopyFiles /SILENT "$INSTDIR\datadir.txt" "$PLUGINSDIR\datadir.txt"
    ${EndIf}

    ; Only THE install in $INSTDIR is replaced. Electron's registered location ($R1, read at
    ; the top) says whether the machine's Electron install is this folder:
    ;   - it is this folder, or nothing is registered (a damaged registry): Electron's own
    ;     uninstaller IN THIS FOLDER runs as an update, and Electron's uninstall entries go
    ;     (its uninstaller removes them too, even with --updated);
    ;   - it is another folder (this one is a copy, or a /D= side install next to a real
    ;     EnvKit): that install's uninstaller and registry entries are NOT touched; only the
    ;     Electron files in this folder are removed, by name.
    !insertmacro EnvKitElectronLocation
    StrCpy $R3 0
    ${If} $R1 == ""
    ${OrIf} $R1 == $INSTDIR
      StrCpy $R3 1
    ${EndIf}
    SetOutPath $TEMP
    ${If} $R3 == 1
    ${AndIf} ${FileExists} "$INSTDIR\Uninstall EnvKit.exe"
      DetailPrint "Removing the classic EnvKit files (update)..."
      ClearErrors
      ExecWait '"$INSTDIR\Uninstall EnvKit.exe" /S /KEEP_APP_DATA /allusers --updated _?=$INSTDIR' $R7
      ClearErrors
    ${EndIf}

    ; What a blocked uninstaller left (or all of it, for a copy), by name.
    !insertmacro EnvKitDeleteElectronFiles
    ${If} $R3 == 1
      ; One EnvKit in Apps & features.
      SetRegView 64
      !insertmacro EnvKitDeleteElectronKeys
      SetRegView 32
      !insertmacro EnvKitDeleteElectronKeys
      !insertmacro SetContext
    ${EndIf}

    CreateDirectory "$INSTDIR"
    SetOutPath $INSTDIR
    ${If} ${FileExists} "$PLUGINSDIR\datadir.txt"
      CopyFiles /SILENT "$PLUGINSDIR\datadir.txt" "$INSTDIR\datadir.txt"
    ${EndIf}
  ${Else}
    DetailPrint "Stopping EnvKit processes in the install folder..."
    !insertmacro EnvKitStopOwnProcesses
    ; A test build from before the window was EnvKit.exe and the CLI envkit-cli.exe (never
    ; released): its window; its CLI was envkit.exe, which the new window now replaces.
    Delete "$INSTDIR\envkit-shell.exe"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro EnvKitStopLeftovers
  !insertmacro EnvKitRepairDataDir

  ; The code-signing cert is no longer trusted (see the header); remove the one an earlier
  ; EnvKit installer added.
  !insertmacro EnvKitRemoveCodeSignTrust

  ; No Defender exclusion for the app folder any more (see the header); drop the one classic
  ; EnvKit or an older build added. Same quoting/env-var form as classic's installer (an
  ; apostrophe in the path can't break it). Harmless when there is none.
  ; Classic EnvKit up to 0.33.0-beta.75 also excluded 20 service PROCESS names machine-wide
  ; (any node.exe, php.exe… went unscanned);
  ; nothing in this app re-adds them, so they go here too.
  System::Call 'kernel32::SetEnvironmentVariable(t "ENVKIT_INSTALLER_INSTDIR", t "$INSTDIR")'
  nsExec::ExecToLog `powershell.exe -NoProfile -WindowStyle Hidden -Command "Remove-MpPreference -ExclusionPath $$env:ENVKIT_INSTALLER_INSTDIR -ErrorAction SilentlyContinue"`
  nsExec::ExecToLog `powershell.exe -NoProfile -WindowStyle Hidden -Command "Remove-MpPreference -ExclusionProcess @('php.exe','php-cgi.exe','nginx.exe','caddy.exe','frankenphp.exe','httpd.exe','mysqld.exe','mariadbd.exe','redis-server.exe','memcached.exe','postgres.exe','mongod.exe','mailpit.exe','mercure.exe','rustfs.exe','node.exe','go.exe','gofmt.exe','bun.exe','deno.exe') -ErrorAction SilentlyContinue"`

  ; electron-updater's `--force-run` (quitAndInstall(isSilent, isForceRunAfter)): start the app
  ; again, as the user (the installer is elevated). The Tauri updater's own `/R` is handled by
  ; the template's .onInstSuccess; both are never passed together.
  ; RunAsUser starts it with the token of the desktop shell (explorer) of the session the
  ; installer runs in, and reports 1 when that session has no shell window (nsis-tauri-utils
  ; run_as_user: GetShellWindow is null): an installer started from a service or an ssh session
  ; (a test; a management tool). Then the app is started in the session of the user who
  ; is logged on at the desktop, through a one-time interactive scheduled task (not elevated).
  ; With nobody logged on there is nowhere to start it. Should RunAsUser ever start the app and
  ; still not report 0, the second start only focuses the window (single instance).
  ClearErrors
  ${GetOptions} $CMDLINE "--force-run" $R0
  ${IfNot} ${Errors}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
    Pop $R9
    ${If} $R9 == 0
      DetailPrint "Started ${PRODUCTNAME} (--force-run)."
    ${Else}
      DetailPrint "No desktop in this session: starting ${PRODUCTNAME} in the logged-on user's session..."
      System::Call 'kernel32::SetEnvironmentVariable(t "ENVKIT_INSTALLER_APP", t "$INSTDIR\${MAINBINARYNAME}.exe")'
      nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -Command "$$e = Get-CimInstance Win32_Process | Where-Object { $$_.Name -eq 'explorer.exe' } | Select-Object -First 1; if (-not $$e) { 'no user is logged on at the desktop'; exit 2 }; $$o = Invoke-CimMethod -InputObject $$e -MethodName GetOwner; $$u = $$o.Domain + '\' + $$o.User; $$t = 'EnvKitStartAfterUpdate'; $$a = New-ScheduledTaskAction -Execute $$env:ENVKIT_INSTALLER_APP; $$p = New-ScheduledTaskPrincipal -UserId $$u -LogonType Interactive -RunLevel Limited; $$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries; Register-ScheduledTask -TaskName $$t -Action $$a -Principal $$p -Settings $$s -Force | Out-Null; Start-ScheduledTask -TaskName $$t; Start-Sleep -Seconds 3; Unregister-ScheduledTask -TaskName $$t -Confirm:$$false; 'started as ' + $$u + ' in session ' + $$e.SessionId"`
      Pop $R9
    ${EndIf}
  ${EndIf}
  ClearErrors
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DetailPrint "Stopping EnvKit processes in the install folder..."
  !insertmacro EnvKitStopOwnProcesses
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; The update pass (the new installer runs this uninstaller with /UPDATE, and so does the switch
  ; back to classic EnvKit: envkit-core switch_back.rs) keeps the trust and the exclusion the next
  ; version relies on, as Electron's ${isUpdated} guard does. So does a manual reinstall/upgrade
  ; that removes the old version first: the Tauri installer runs the old uninstaller IN PLACE
  ; (`_?=$INSTDIR`, so $EXEDIR is the install folder) and without /UPDATE, where electron-builder
  ; passes --updated. A real uninstall (Apps & features, uninstall.exe) runs from the copy NSIS
  ; makes in %TEMP%.
  ${If} $UpdateMode <> 1
  ${AndIf} "$EXEDIR" != "$INSTDIR"
    ; CodeSignCertAdded: written only by installers up to 1.0.1. An install since 1.0.2 removed
    ; the value and the cert (EnvKitRemoveCodeSignTrust), unless a classic EnvKit was still
    ; installed next to it; then it is still here, and a "1" means one of those added the cert.
    ReadRegStr $R8 HKLM "${ENVKIT_STATE_KEY}" "CodeSignCertAdded"
    ${If} $R8 == "1"
      nsExec::ExecToLog 'certutil.exe -delstore Root ${ENVKIT_CODESIGN_THUMB}'
    ${EndIf}
    DeleteRegValue HKLM "${ENVKIT_STATE_KEY}" "CodeSignCertAdded"
    DeleteRegKey /ifempty HKLM "${ENVKIT_STATE_KEY}"
    ; The install-location key (HKLM\Software\EnvKit\EnvKit) Tauri keeps for a later reinstall
    ; unless "delete app data" is ticked; electron-builder's uninstaller removes its own.
    DeleteRegKey HKLM "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKLM "${MANUKEY}"
    ; The language picked in the installer, kept per user under the same key name.
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
    ; The local CA (trusted in the machine Root store by the helper, or in the user's), both
    ; stores as Electron's customUnInstall; a missing one only logs a non-zero exit. The data
    ; folder (and the CA files in it) stays.
    ; Not while an Electron EnvKit is still installed on this machine (this build put somewhere
    ; else with /D=, next to it: an install check): the CA is then that install's too.
    !insertmacro EnvKitElectronInstalled
    ${If} $R6 == ""
      nsExec::ExecToLog 'certutil.exe -delstore Root "EnvKit Local CA"'
      nsExec::ExecToLog 'certutil.exe -delstore -user Root "EnvKit Local CA"'
      ; The wildcard resolver's NRPT rule (Settings → Local DNS, #224; envkit-helper nrpt.rs):
      ; with the app gone nothing answers on 127.0.0.1:53. Only rules tagged "EnvKit" (this
      ; app's and classic EnvKit's own tag); another tool's rules stay.
      nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -Command "Get-DnsClientNrptRule | Where-Object { $$_.Comment -eq 'EnvKit' } | Remove-DnsClientNrptRule -Force; ipconfig /flushdns | Out-Null"`
    ${EndIf}
    ; Reads datadir.txt, so before it goes.
    !insertmacro EnvKitGoodbyePage
    ; datadir.txt is this install's note of where the data is; with the app gone it goes too
    ; (the user pointer in %LOCALAPPDATA% stays, as with Electron).
    Delete "$INSTDIR\datadir.txt"
    RMDir "$INSTDIR"
    System::Call 'kernel32::SetEnvironmentVariable(t "ENVKIT_INSTALLER_INSTDIR", t "$INSTDIR")'
    nsExec::ExecToLog `powershell.exe -NoProfile -WindowStyle Hidden -Command "Remove-MpPreference -ExclusionPath $$env:ENVKIT_INSTALLER_INSTDIR -ErrorAction SilentlyContinue"`
  ${EndIf}
!macroend
