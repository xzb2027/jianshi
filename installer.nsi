; 简示 安装脚本（NSIS 3 / Unicode）
; 构建产物：dist\简示_v2027.1.2_安装包.exe

Unicode true

!define APP_NAME "简示"
!define APP_VERSION "2027.1.2"
!define APP_PUBLISHER "xzb2027"
!define APP_EXE "简示.exe"
!define APP_SRC_EXE "dist\build\jianshi.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define LEGACY_NAME "IME-Indicator"

; 安装前是否已存在主程序（用于区分全新安装与升级安装）
Var WasInstalled

Name "${APP_NAME} ${APP_VERSION}"
OutFile "简示_v${APP_VERSION}_安装包.exe"
InstallDir "$PROGRAMFILES64\${APP_NAME}"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show

VIProductVersion "2027.1.2.0"
VIAddVersionKey /LANG=2052 "ProductName" "${APP_NAME}"
VIAddVersionKey /LANG=2052 "FileDescription" "${APP_NAME} 安装程序"
VIAddVersionKey /LANG=2052 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=2052 "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey /LANG=2052 "LegalCopyright" "MIT License, Copyright (c) 2026 HaujetZhao"

!define MUI_ICON "rust_indicator\assets\icon.ico"
!define MUI_UNICON "rust_indicator\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_BITMAP "installer-assets\header.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP "installer-assets\welcome.bmp"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchSettings
!define MUI_FINISHPAGE_RUN_TEXT "立即运行 ${APP_NAME} 并打开设置"

!include "MUI2.nsh"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"

Function LaunchSettings
  ExecShell "open" "$INSTDIR\${APP_EXE}" "--settings"
FunctionEnd

Function .onInit
  ; 从 64 位卸载项读回旧安装目录（仅当用户未通过 /D 指定其他目录时）
  SetRegView 64
  StrCpy $R0 "$PROGRAMFILES64\${APP_NAME}"
  StrCmp $INSTDIR $R0 0 done_dir_read
  ReadRegStr $R0 HKLM "${UNINSTALL_KEY}" "InstallLocation"
  StrCmp $R0 "" done_dir_read
  StrCpy $INSTDIR $R0
  done_dir_read:
  SetRegView 32
  StrCpy $WasInstalled "0"
  IfFileExists "$INSTDIR\${APP_EXE}" 0 +2
    StrCpy $WasInstalled "1"
FunctionEnd

; ============================================================================
; 安装区段
; ============================================================================

Section "简示 主程序（必需）" SEC_MAIN
  SectionIn RO

  ; 关闭正在运行的旧实例，避免覆盖 exe 失败
  nsExec::ExecToLog 'taskkill /IM "${APP_EXE}" /F'
  Pop $0
  nsExec::ExecToLog 'taskkill /IM "${LEGACY_NAME}.exe" /F'
  Pop $0
  Sleep 300

  SetOutPath "$INSTDIR"
  File /oname=${APP_EXE} "${APP_SRC_EXE}"
  File "LICENSE"
  File "README.md"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; 开始菜单：带 --settings 启动，直接把设置窗口打开
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "--settings" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"

  ; 控制面板卸载项（64 位视图）
  SetRegView 64
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1
  SetRegView 32
SectionEnd

Section "开机自动启动" SEC_AUTOSTART
  ; 写入当前用户 Run 项；与托盘菜单和设置窗口的开关使用同一个注册表值
  SetRegView 64
  ; 升级安装不重新开启用户已关闭的自启；全新安装才写入
  StrCmp $WasInstalled "1" skip_autostart
  ; 已有同名计划任务（用户曾以管理员开启）时不再写 Run，避免登录双开
  nsExec::ExecToStack 'schtasks /Query /TN "${APP_NAME}"'
  Pop $0
  Pop $1
  StrCmp $0 "0" skip_autostart
  WriteRegStr HKCU "${RUN_KEY}" "${APP_NAME}" '"$INSTDIR\${APP_EXE}" --autostart'
  DeleteRegValue HKCU "${RUN_KEY}" "${LEGACY_NAME}"
  skip_autostart:
  SetRegView 32
SectionEnd

Section /o "创建桌面快捷方式" SEC_DESKTOP
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "--settings" "$INSTDIR\${APP_EXE}" 0
SectionEnd

LangString DESC_SEC_MAIN ${LANG_SIMPCHINESE} "安装简示主程序、开始菜单快捷方式与卸载程序。"
LangString DESC_SEC_AUTOSTART ${LANG_SIMPCHINESE} "登录 Windows 后自动启动简示，可在设置窗口或托盘菜单中随时关闭。"
LangString DESC_SEC_DESKTOP ${LANG_SIMPCHINESE} "在桌面创建简示快捷方式，双击即可打开设置。"

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_MAIN} $(DESC_SEC_MAIN)
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_AUTOSTART} $(DESC_SEC_AUTOSTART)
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_DESKTOP} $(DESC_SEC_DESKTOP)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ============================================================================
; 卸载
; ============================================================================

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /IM "${APP_EXE}" /F'
  Pop $0
  nsExec::ExecToLog 'taskkill /IM "${LEGACY_NAME}.exe" /F'
  Pop $0
  Sleep 300

  ; 清理当前用户的开机自启（注册表 Run 与管理员模式的任务计划）
  SetRegView 64
  DeleteRegValue HKCU "${RUN_KEY}" "${APP_NAME}"
  DeleteRegValue HKCU "${RUN_KEY}" "${LEGACY_NAME}"
  SetRegView 32

  nsExec::ExecToLog 'schtasks /Delete /TN "${APP_NAME}" /F'
  Pop $0
  nsExec::ExecToLog 'schtasks /Delete /TN "${LEGACY_NAME}" /F'
  Pop $0

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  SetRegView 64
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  SetRegView 32

  ; 说明：%APPDATA%\简示 下的配置与日志有意保留
SectionEnd
