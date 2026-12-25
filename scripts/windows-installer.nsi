Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
AllowSkipFiles off

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef VERSION
  !error "VERSION is required"
!endif
!ifndef SRC_EXE
  !error "SRC_EXE is required"
!endif
!ifndef OUTFILE
  !error "OUTFILE is required"
!endif
!ifndef LICENSE_FILE
  !error "LICENSE_FILE is required"
!endif
!ifndef NOTICES_FILE
  !error "NOTICES_FILE is required"
!endif

!define APP_NAME "MS Key"
!define APP_EXE "MSKey.exe"
!define APP_PUBLISHER "Bui Dang Minh"
!define APP_URL "https://github.com/buidangminh23/ms-key"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\MSKey"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define AUTOSTART_TASK "MSKeyAutoStart"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\MS Key"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
BrandingText "${APP_NAME} ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ABORTWARNING
!define MUI_ICON "${BRANDING_DIR}\mskey.ico"
!define MUI_UNICON "${BRANDING_DIR}\mskey.ico"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_BITMAP "${BRANDING_DIR}\installer-header.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${BRANDING_DIR}\installer-sidebar.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "${BRANDING_DIR}\installer-sidebar.bmp"
!define MUI_INSTFILESPAGE_PROGRESSBAR smooth
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_PARAMETERS "--show"
!define MUI_FINISHPAGE_RUN_TEXT "Mở MS Key ngay"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "Vietnamese"

Var AppWasRunning

!macro DefineShutdown UN
Function ${UN}AppIsLocked
  StrCpy $0 0
  ${If} ${FileExists} "$INSTDIR\${APP_EXE}"
    ClearErrors
    FileOpen $1 "$INSTDIR\${APP_EXE}" a
    ${If} ${Errors}
      StrCpy $0 1
    ${Else}
      FileClose $1
    ${EndIf}
    ClearErrors
  ${EndIf}
FunctionEnd

Function ${UN}WaitForRelease
  ${For} $2 1 20
    Call ${UN}AppIsLocked
    ${If} $0 = 0
      ${Break}
    ${EndIf}
    Sleep 250
  ${Next}
FunctionEnd

Function ${UN}FindAppProcess
  nsExec::Exec /TIMEOUT=15000 '"$SYSDIR\cmd.exe" /D /C ""$SYSDIR\tasklist.exe" /NH /FI "IMAGENAME eq ${APP_EXE}" | "$SYSDIR\find.exe" /I "${APP_EXE}""'
  Pop $1
FunctionEnd

Function ${UN}StartAppAgain
  ${If} $AppWasRunning = 1
    Call ${UN}FindAppProcess
    ${GetParameters} $4
    ClearErrors
    ${GetOptions} $4 "/NOLAUNCH" $5
    ${If} ${Errors}
    ${AndIf} $1 == "1"
    ${AndIf} ${FileExists} "$INSTDIR\${APP_EXE}"
      UserInfo::GetAccountType
      Pop $1
      ${If} $1 == "Admin"
        Exec '"$WINDIR\explorer.exe" "$INSTDIR\${APP_EXE}"'
      ${Else}
        Exec '"$INSTDIR\${APP_EXE}"'
      ${EndIf}
    ${EndIf}
    ClearErrors
  ${EndIf}
FunctionEnd

Function ${UN}StopRunningApp
  StrCpy $AppWasRunning 0
  Call ${UN}AppIsLocked
  ${If} $0 = 1
    Call ${UN}FindAppProcess
    ${If} $1 == "0"
      StrCpy $AppWasRunning 1
    ${EndIf}
  ${EndIf}
  nsExec::Exec /TIMEOUT=5000 '"$SYSDIR\taskkill.exe" /F /IM ${APP_EXE}'
  Pop $1
  nsExec::Exec /TIMEOUT=5000 '"$SYSDIR\taskkill.exe" /F /IM mskey-win.exe'
  Pop $1
  Call ${UN}WaitForRelease
FunctionEnd
!macroend

!insertmacro DefineShutdown ""
!insertmacro DefineShutdown "un."

Function un.TaskExists
  nsExec::Exec /TIMEOUT=15000 '"$SYSDIR\schtasks.exe" /Query /TN ${AUTOSTART_TASK}'
  Pop $1
  ${If} $1 == "0"
    StrCpy $0 1
  ${Else}
    StrCpy $0 0
  ${EndIf}
FunctionEnd

!macro StopWithError UN MESSAGE
  Call ${UN}StartAppAgain
  SetErrorLevel 2
  MessageBox MB_OK|MB_ICONSTOP "${MESSAGE}" /SD IDOK
  Abort "${MESSAGE}"
!macroend

Section "MS Key" SecMain
  SectionIn RO
  Call StopRunningApp
  ${If} $0 = 1
  ${AndIfNot} ${Silent}
    ExecShellWait "runas" "$SYSDIR\taskkill.exe" "/F /IM ${APP_EXE}" SW_HIDE
    Call WaitForRelease
  ${EndIf}
  ${If} $0 = 1
    !insertmacro StopWithError "" "Không thay được $INSTDIR\${APP_EXE} vì MS Key đang chạy hoặc tệp đang bị khoá, nên chưa cài đặt gì. Hãy thoát MS Key từ khay hệ thống rồi chạy lại trình cài đặt."
  ${EndIf}
  ClearErrors
  SetOutPath "$INSTDIR"
  File "/oname=${APP_EXE}" "${SRC_EXE}"
  File "/oname=LICENSE.txt" "${LICENSE_FILE}"
  File "/oname=THIRD-PARTY-NOTICES.txt" "${NOTICES_FILE}"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  ${If} ${Errors}
    !insertmacro StopWithError "" "Không ghi được tệp vào $INSTDIR nên việc cài đặt đã dừng."
  ${EndIf}

  CreateDirectory "$SMPROGRAMS\MS Key"
  CreateShortcut "$SMPROGRAMS\MS Key\MS Key.lnk" "$INSTDIR\${APP_EXE}" "--show" "$INSTDIR\${APP_EXE}" 0
  CreateShortcut "$SMPROGRAMS\MS Key\Gỡ cài đặt MS Key.lnk" "$INSTDIR\Uninstall.exe"

  ReadRegStr $0 HKCU "${RUN_KEY}" "MSKey"
  ${If} $0 != ""
    WriteRegStr HKCU "${RUN_KEY}" "MSKey" '"$INSTDIR\${APP_EXE}"'
  ${EndIf}

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"

  ${If} ${Silent}
    Call StartAppAgain
  ${EndIf}
SectionEnd

Section "Uninstall"
  StrCpy $AppWasRunning 0
  Call un.TaskExists
  ${If} $0 = 1
    nsExec::Exec /TIMEOUT=15000 '"$SYSDIR\schtasks.exe" /Delete /TN ${AUTOSTART_TASK} /F'
    Pop $1
    Call un.TaskExists
  ${EndIf}
  ${If} $0 = 1
  ${AndIf} ${Silent}
    !insertmacro StopWithError "un." "Không xoá được tác vụ tự khởi động ${AUTOSTART_TASK} nên chưa gỡ gì. Hãy gỡ lại và chọn Yes khi Windows hỏi quyền quản trị."
  ${EndIf}
  StrCpy $6 $0
  Call un.StopRunningApp
  StrCpy $3 $0
  StrCpy $0 $6
  ${If} $3 = 1
  ${OrIf} $0 = 1
    ${IfNot} ${Silent}
      ExecShellWait "runas" "$SYSDIR\cmd.exe" '/D /C ""$SYSDIR\taskkill.exe" /F /IM ${APP_EXE} & "$SYSDIR\schtasks.exe" /Delete /TN ${AUTOSTART_TASK} /F"' SW_HIDE
      Call un.WaitForRelease
      StrCpy $3 $0
      Call un.TaskExists
    ${EndIf}
  ${EndIf}
  ${If} $3 = 1
    !insertmacro StopWithError "un." "Không xoá được $INSTDIR\${APP_EXE} vì MS Key đang chạy hoặc tệp đang bị khoá, nên chưa gỡ gì. Hãy thoát MS Key từ khay hệ thống rồi gỡ lại."
  ${EndIf}
  ${If} $0 = 1
    !insertmacro StopWithError "un." "Không xoá được tác vụ tự khởi động ${AUTOSTART_TASK} nên chưa gỡ gì. Hãy gỡ lại và chọn Yes khi Windows hỏi quyền quản trị."
  ${EndIf}
  Delete "$INSTDIR\${APP_EXE}"
  ${If} ${FileExists} "$INSTDIR\${APP_EXE}"
    !insertmacro StopWithError "un." "Không xoá được $INSTDIR\${APP_EXE} nên việc gỡ cài đặt đã dừng. Hãy thử lại sau."
  ${EndIf}
  DeleteRegValue HKCU "${RUN_KEY}" "MSKey"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\MS Key\MS Key.lnk"
  Delete "$SMPROGRAMS\MS Key\Gỡ cài đặt MS Key.lnk"
  RMDir "$SMPROGRAMS\MS Key"
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
