; Chameleon Reader · single-user Unicode Windows setup.
; installer.ps1 generates InstallFiles and RemoveFiles from one portable folder.
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
ManifestSupportedOS all
ManifestLongPathAware true
SetCompressor /FINAL /SOLID zlib
AllowSkipFiles off
ShowInstDetails nevershow
ShowUninstDetails nevershow
InstProgressFlags smooth
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "Sections.nsh"
!include "x64.nsh"
!include "${PAYLOAD_LIST}"

!define PRODUCT "变色龙阅读器"
!define PROGRAM "变色龙.exe"
!define PROJECT "https://github.com/e1ement-chem/Chameleon-Reader"
!ifdef CHECK_HOME
  !define KEY "Software\${CHECK_ID}"
  !define START_MENU "${CHECK_HOME}\开始菜单"
  !define DESKTOP_DIR "${CHECK_HOME}\桌面"
  InstallDir "${CHECK_HOME}\安装 位置"
!else
  !define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Chameleon-Reader"
  !define START_MENU "$SMPROGRAMS"
  !define DESKTOP_DIR "$DESKTOP"
  InstallDir "$LOCALAPPDATA\Programs\Chameleon-Reader"
!endif

Name "${PRODUCT} ${APP_VERSION}"
OutFile "${OUT_FILE}"
BrandingText "${PRODUCT}  ${APP_VERSION}"
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey /LANG=2052 ProductName "${PRODUCT}"
VIAddVersionKey /LANG=2052 ProductVersion "${APP_VERSION}"
VIAddVersionKey /LANG=2052 FileVersion "${APP_VERSION}.0"
VIAddVersionKey /LANG=2052 FileDescription "${PRODUCT}安装程序"
VIAddVersionKey /LANG=2052 CompanyName "e1ement-chem"
VIAddVersionKey /LANG=2052 LegalCopyright "Chameleon Reader contributors"

!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!define MUI_ABORTWARNING
!define MUI_WELCOMEFINISHPAGE_BITMAP "${ART}"
!define MUI_LICENSEPAGE_TEXT_TOP "变色龙阅读器自有代码采用 GNU GPL v3。随附组件、模型、字体和书籍分别适用各自的许可声明。"
!define MUI_LICENSEPAGE_BUTTON "下一步(&N) >"
!define MUI_LICENSEPAGE_TEXT_BOTTOM "可在安装目录查看 LICENSE、notices 与各组件的许可。"
!insertmacro MUI_PAGE_LICENSE "${LICENSE_PATH}"
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_COMPONENTSPAGE_TEXT_TOP "选择安装选项。书架和阅读进度会保留。"
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE ValidateDestination
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\${PROGRAM}"
!define MUI_FINISHPAGE_RUN_TEXT "启动${PRODUCT}"
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "卸载将移除程序和快捷方式。书架、已下载的书和阅读进度会保留。"
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Var Previous
Var Arguments
Var Problem

; Never write over an unrelated folder, including when a directory is
; provided via /D= in silent mode.
Function CheckDestination
  StrCpy $Problem ""
  StrCmp $Previous "" fresh
  StrCmp $INSTDIR $Previous upgrade
  StrCpy $Problem "请在原目录升级。若要更换目录，请先卸载旧版。"
  Return
fresh:
  FindFirst $0 $1 "$INSTDIR\*"
read_entry:
  StrCmp $1 "" done
  StrCmp $1 "." next_entry
  StrCmp $1 ".." next_entry
  StrCpy $Problem "所选文件夹里已有文件，请选择一个空文件夹。"
  Goto done
next_entry:
  FindNext $0 $1
  Goto read_entry
done:
  FindClose $0
  Return
upgrade:
  IfFileExists "$INSTDIR\${PROGRAM}" 0 finished
  ClearErrors
  FileOpen $0 "$INSTDIR\${PROGRAM}" a
  IfErrors busy
  FileClose $0
  Return
busy:
  StrCpy $Problem "请先从托盘退出${PRODUCT}，然后重试。"
finished:
FunctionEnd

Function ValidateDestination
  Call CheckDestination
  StrCmp $Problem "" valid
  MessageBox MB_ICONEXCLAMATION|MB_OK "$Problem" /SD IDOK
  SetErrorLevel 2
  Abort
valid:
FunctionEnd

Section "${PRODUCT}" Main
  SectionIn RO
  Call ValidateDestination
  !insertmacro InstallFiles
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  !ifdef CHECK_HOME
    CreateDirectory "${START_MENU}"
    CreateDirectory "${DESKTOP_DIR}"
  !endif
  CreateShortcut "${START_MENU}\${PRODUCT}.lnk" "$INSTDIR\${PROGRAM}"
  WriteRegStr HKCU "${KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${KEY}" "Publisher" "e1ement-chem"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\${PROGRAM},0"
  WriteRegStr HKCU "${KEY}" "URLInfoAbout" "${PROJECT}"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "EstimatedSize" ${ESTIMATED_KB}
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
SectionEnd

Section /o "创建桌面快捷方式" Shortcut
  CreateShortcut "${DESKTOP_DIR}\${PRODUCT}.lnk" "$INSTDIR\${PROGRAM}"
  WriteRegDWORD HKCU "${KEY}" "DesktopShortcut" 1
SectionEnd

Section -Complete
  ${IfNot} ${SectionIsSelected} ${Shortcut}
    ReadRegDWORD $0 HKCU "${KEY}" "DesktopShortcut"
    StrCmp $0 1 0 +2
    Delete "${DESKTOP_DIR}\${PRODUCT}.lnk"
    WriteRegDWORD HKCU "${KEY}" "DesktopShortcut" 0
  ${EndIf}
  SetErrorLevel 0
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${Main} "安装主程序、内置书源、字体、识别模型和离线手册。"
  !insertmacro MUI_DESCRIPTION_TEXT ${Shortcut} "在当前用户的桌面创建一个快捷方式。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP|MB_OK "需要 64 位 Windows。" /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  SetShellVarContext current
  ReadRegStr $Previous HKCU "${KEY}" "InstallLocation"
  StrCmp $Previous "" no_previous
  StrCpy $INSTDIR "$Previous"
  ReadRegDWORD $0 HKCU "${KEY}" "DesktopShortcut"
  StrCmp $0 1 0 no_previous
  !insertmacro SelectSection ${Shortcut}
no_previous:
  ${GetParameters} $Arguments
  ClearErrors
  ${GetOptions} "$Arguments" "/DESKTOP" $0
  IfErrors end_init
  !insertmacro SelectSection ${Shortcut}
end_init:
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext current
  ReadRegStr $Previous HKCU "${KEY}" "InstallLocation"
  StrCmp $Previous $INSTDIR 0 wrong_dir
  IfFileExists "$INSTDIR\${PROGRAM}" 0 ready
  ClearErrors
  FileOpen $0 "$INSTDIR\${PROGRAM}" a
  IfErrors busy
  FileClose $0
  Goto ready
busy:
  MessageBox MB_ICONEXCLAMATION|MB_OK "请先从托盘退出${PRODUCT}，然后再卸载。" /SD IDOK
  Abort
wrong_dir:
  MessageBox MB_ICONEXCLAMATION|MB_OK "安装目录已变化，请在原位置卸载。" /SD IDOK
  Abort
ready:
FunctionEnd

Section "Uninstall"
  SetOutPath "$TEMP"
  !insertmacro RemoveFiles
  Delete "${START_MENU}\${PRODUCT}.lnk"
  ReadRegDWORD $0 HKCU "${KEY}" "DesktopShortcut"
  StrCmp $0 1 0 +2
  Delete "${DESKTOP_DIR}\${PRODUCT}.lnk"
  DeleteRegKey HKCU "${KEY}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
