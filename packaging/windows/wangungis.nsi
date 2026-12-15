; NSIS installer, per-user (no admin).
; makensis /DVERSION=0.1.0 /DSRCDIR=<dir with wangungis.exe, LICENSE, OFL-*.txt> wangungis.nsi
; Icon and licence paths are relative to this file; the repo root is two levels up.
Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "pass /DVERSION=x.y.z"
!endif
!ifndef SRCDIR
  !error "pass /DSRCDIR=<dir>"
!endif

Name "WangunGIS"
OutFile "WangunGIS-${VERSION}-windows-x86_64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\WangunGIS"
InstallDirRegKey HKCU "Software\WangunGIS" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\WangunGIS"

!define MUI_ICON "..\..\ui\assets\icon.ico"
!define MUI_UNICON "..\..\ui\assets\icon.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_LICENSE "..\..\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\wangungis.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "WangunGIS"
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "${SRCDIR}\wangungis.exe"
  File "${SRCDIR}\LICENSE"
  File "${SRCDIR}\OFL-*.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\WangunGIS"
  CreateShortcut "$SMPROGRAMS\WangunGIS\WangunGIS.lnk" "$INSTDIR\wangungis.exe"
  CreateShortcut "$SMPROGRAMS\WangunGIS\Uninstall WangunGIS.lnk" "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\WangunGIS" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "WangunGIS"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "WangunGIS contributors"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\wangungis.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\wangungis.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\OFL-*.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\WangunGIS\WangunGIS.lnk"
  Delete "$SMPROGRAMS\WangunGIS\Uninstall WangunGIS.lnk"
  RMDir "$SMPROGRAMS\WangunGIS"
  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\WangunGIS"
SectionEnd
