; OpenMeeting Windows Installer (NSIS)
; Driven by tools/build-installer.ps1 and .github/workflows/release.yml
; Defines: PRODUCT_NAME, PRODUCT_VERSION, SOURCE_EXE, OUTPUT_FILE

!include "MUI2.nsh"

!ifndef PRODUCT_NAME
  !define PRODUCT_NAME "OpenMeeting"
!endif
!ifndef PRODUCT_VERSION
  !define PRODUCT_VERSION "1.11.2"
!endif
!ifndef SOURCE_EXE
  !define SOURCE_EXE "..\target\release\openmeeting.exe"
!endif
!ifndef OUTPUT_FILE
  !define OUTPUT_FILE "..\dist\OpenMeeting-Setup-${PRODUCT_VERSION}.exe"
!endif

!define PRODUCT_PUBLISHER "OpenMeeting (MIT rebuild of Meetily)"
!define PRODUCT_WEB_SITE "https://github.com/yravg/OpenMeeting"
!define UNINSTALL_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_NAME}"

Name "${PRODUCT_NAME} ${PRODUCT_VERSION}"
OutFile "${OUTPUT_FILE}"
Unicode True
InstallDir "$LOCALAPPDATA\Programs\${PRODUCT_NAME}"
InstallDirRegKey HKCU "${UNINSTALL_REG_KEY}" "InstallLocation"
RequestExecutionLevel user

; App and uninstaller icons
!define MUI_ICON "${NSISDIR}\Contrib\Graphics\Icons\modern-install.ico"
!define MUI_UNICON "${NSISDIR}\Contrib\Graphics\Icons\modern-uninstall.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\OpenMeeting.exe"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "OpenMeeting (required)" SecMain
  SectionIn RO
  SetOutPath "$INSTDIR"

  ; Main executable
  File "/oname=OpenMeeting.exe" "${SOURCE_EXE}"

  ; Runtime helper script
  SetOutPath "$INSTDIR\resources"
  File "..\scripts\diarize.py"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${PRODUCT_NAME}"
  CreateShortCut "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk" "$INSTDIR\OpenMeeting.exe" "" "$INSTDIR\OpenMeeting.exe" 0
  CreateShortCut "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0

  ; Desktop shortcut
  CreateShortCut "$DESKTOP\${PRODUCT_NAME}.lnk" "$INSTDIR\OpenMeeting.exe" "" "$INSTDIR\OpenMeeting.exe" 0

  ; Write uninstaller and register in Windows Settings > Apps
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayName" "${PRODUCT_NAME}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayVersion" "${PRODUCT_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "Publisher" "${PRODUCT_PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "URLInfoAbout" "${PRODUCT_WEB_SITE}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayIcon" "$INSTDIR\OpenMeeting.exe"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk"
  RMDir "$SMPROGRAMS\${PRODUCT_NAME}"

  Delete "$INSTDIR\resources\diarize.py"
  RMDir "$INSTDIR\resources"
  Delete "$INSTDIR\OpenMeeting.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINSTALL_REG_KEY}"
SectionEnd
