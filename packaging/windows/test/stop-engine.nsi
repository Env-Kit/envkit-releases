; A small installer around the part of hooks.nsh that stops a running EnvKit, for
; crates/envkitd/tests/installer_stop_e2e.rs. It touches nothing but the folder given with /D=:
; no registry, no other hook. OUT, ENVKIT_ENGINE_PIPES and ENVKIT_ENGINE_WAIT come from the test.
Unicode true
; Two variables of hooks.nsh belong to hooks this script does not run.
!pragma warning disable 6001
SetCompress off
RequestExecutionLevel user
Name "EnvKit stop test"
OutFile "${OUT}"
!include MUI2.nsh
!include FileFunc.nsh
!include x64.nsh
!include "${__FILEDIR__}\..\hooks.nsh"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ; Never a real install: only a folder the test made.
  ${IfNot} ${FileExists} "$INSTDIR\installer-stop-test"
    SetErrorLevel 9
    Quit
  ${EndIf}
FunctionEnd

Function un.onInit
  ${IfNot} ${FileExists} "$INSTDIR\installer-stop-test"
    SetErrorLevel 9
    Quit
  ${EndIf}
FunctionEnd

Section Install
  !insertmacro EnvKitStopOwnProcesses
  SetOutPath $INSTDIR
  FileOpen $0 "$INSTDIR\installed" w
  FileClose $0
  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section Uninstall
  !insertmacro EnvKitStopOwnProcesses
  Delete "$INSTDIR\installed"
SectionEnd
