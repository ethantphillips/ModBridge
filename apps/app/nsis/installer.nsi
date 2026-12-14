; Keep upgrades in place. Never run a legacy MSI, global uninstaller or runtime installer.
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
ManifestDPIAwareness PerMonitorV2
SetCompressor /SOLID "{{compression}}"

!include MUI2.nsh
!include FileFunc.nsh
!include x64.nsh
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
!include "utils.nsh"
!include "FileAssociation.nsh"

!define INSTALLMODE "{{install_mode}}"
!if "${INSTALLMODE}" != "currentUser"
	!error "ModBridge supports only per-user installation"
!endif
!define ARCH "{{arch}}"
!define PRODUCTNAME "{{product_name}}"
!define MAINBINARYNAME "{{main_binary_name}}"
!define BUNDLEID "{{bundle_id}}"
!define VERSION "{{version}}"
!define PRODUCTKEY "Software\\{{manufacturer}}\${PRODUCTNAME}"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define APP "$INSTDIR\${MAINBINARYNAME}.exe"
!define OPENCOMMAND '$\"${APP}$\" $\"%1$\"'

Name "${PRODUCTNAME}"
OutFile "{{out_file}}"
InstallDir "$LOCALAPPDATA\${PRODUCTNAME}"
VIProductVersion "{{version_with_build}}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME} Setup"
VIAddVersionKey "LegalCopyright" "{{copyright}}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
{{#if uninstaller_sign_cmd}}
!uninstfinalize '{{uninstaller_sign_cmd}}'
{{/if}}

Var PassiveMode
Var UpdateMode
Var NoShortcutMode

!define MUI_WELCOMEPAGE_TEXT "Setup will install ${PRODUCTNAME} for your Windows account in:$\r$\n$INSTDIR$\r$\n$\r$\nClose ${PRODUCTNAME} before continuing. Your profiles and settings will be kept.$\r$\n$\r$\n${PRODUCTNAME} uses the Microsoft Edge WebView2 Runtime included with Windows 11. Setup will not install or change this runtime."
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "${APP}"
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(createDesktop)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateDesktopShortcut
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
{{#each languages}}
!insertmacro MUI_LANGUAGE "{{this}}"
{{/each}}
{{#each language_files}}
!include "{{this}}"
{{/each}}

Function .onInit
	!insertmacro SetContext
	StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
	; Preserve the existing user's chosen location from older NSIS releases.
	ReadRegStr $0 HKCU "${PRODUCTKEY}" ""
	${If} $0 != ""
	${AndIf} ${FileExists} "$0\${MAINBINARYNAME}.exe"
	${AndIf} ${FileExists} "$0\uninstall.exe"
		StrCpy $INSTDIR $0
	${EndIf}

	${GetOptions} $CMDLINE "/P" $0
	${IfNot} ${Errors}
		StrCpy $PassiveMode 1
	${EndIf}
	${GetOptions} $CMDLINE "/UPDATE" $0
	${IfNot} ${Errors}
		StrCpy $UpdateMode 1
	${EndIf}
	${GetOptions} $CMDLINE "/NS" $0
	${IfNot} ${Errors}
		StrCpy $NoShortcutMode 1
	${EndIf}
FunctionEnd

Function SkipIfPassive
	${If} $PassiveMode = 1
		Abort
	${EndIf}
FunctionEnd

Function CreateDesktopShortcut
	${If} $NoShortcutMode != 1
	${AndIf} $UpdateMode != 1
		CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "${APP}"
		!insertmacro SetLnkAppUserModelId "$DESKTOP\${PRODUCTNAME}.lnk"
	${EndIf}
FunctionEnd

; Allow the updater time to exit without terminating a separate portable copy.
!macro WaitForApp
	StrCpy $1 20
	retry:
	${If} ${FileExists} "${APP}"
		ClearErrors
		FileOpen $0 "${APP}" a
		${If} ${Errors}
			IntOp $1 $1 - 1
			${If} $1 > 0
				Sleep 250
				Goto retry
			${EndIf}
			MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Cannot change ${APP}. Close ${PRODUCTNAME} and check that you can write to this folder." /SD IDCANCEL IDRETRY retry
			Abort
		${EndIf}
		FileClose $0
	${EndIf}
!macroend

Section Install
	ClearErrors
	SetOutPath "$INSTDIR"
	${If} ${Errors}
		MessageBox MB_OK|MB_ICONEXCLAMATION "Cannot write to $INSTDIR." /SD IDOK
		Abort
	${EndIf}
	!insertmacro WaitForApp
	File "{{main_binary_path}}"
	{{#each resources_dirs}}
	CreateDirectory "$INSTDIR\\{{this}}"
	{{/each}}
	{{#each resources}}
	File "/oname={{this.[1]}}" "{{no-escape @key}}"
	{{/each}}
	{{#each binaries}}
	File "/oname={{this}}" "{{no-escape @key}}"
	{{/each}}
	WriteUninstaller "$INSTDIR\uninstall.exe"

	WriteRegStr HKCU "${PRODUCTKEY}" "" "$INSTDIR"
	WriteRegStr HKCU "${UNINSTKEY}" "MainBinaryName" "${MAINBINARYNAME}.exe"
	WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
	WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" '$\"${APP}$\"'
	WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
	WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "{{manufacturer}}"
	WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" '$\"$INSTDIR$\"'
	WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '$\"$INSTDIR\uninstall.exe$\"'
	WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
	WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
	WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" {{estimated_size}}

	{{#each file_associations as |association|}}
	{{#each association.ext as |ext|}}
	ReadRegStr $0 HKCU "Software\Classes\.{{ext}}" ""
	${If} $0 == "{{or association.name ext}}"
		WriteRegStr HKCU "Software\Classes\\{{or association.name ext}}\shell\open\command" "" '${OPENCOMMAND}'
	${ElseIf} $UpdateMode != 1
		!insertmacro APP_ASSOCIATE "{{ext}}" "{{or association.name ext}}" "{{association-description association.description ext}}" "${APP},0" "Open with ${PRODUCTNAME}" '${OPENCOMMAND}'
	${EndIf}
	{{/each}}
	{{/each}}
	{{#each deep_link_protocols as |protocol|}}
	WriteRegStr HKCU "Software\Classes\\{{protocol}}" "URL Protocol" ""
	WriteRegStr HKCU "Software\Classes\\{{protocol}}" "" "URL:${BUNDLEID} protocol"
	WriteRegStr HKCU "Software\Classes\\{{protocol}}\DefaultIcon" "" '$\"${APP}$\",0'
	WriteRegStr HKCU "Software\Classes\\{{protocol}}\shell\open\command" "" '${OPENCOMMAND}'
	{{/each}}
	!insertmacro UPDATEFILEASSOC

	${If} $NoShortcutMode != 1
	${AndIf} $UpdateMode != 1
		CreateShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "${APP}"
		!insertmacro SetLnkAppUserModelId "$SMPROGRAMS\${PRODUCTNAME}.lnk"
	${EndIf}
	${If} $PassiveMode = 1
	${OrIf} ${Silent}
		Call CreateDesktopShortcut
		SetAutoClose true
	${EndIf}
SectionEnd

Function .onInstSuccess
	; Tauri's quiet updater passes /S /UPDATE and optionally /R /ARGS ...
	${If} $PassiveMode = 1
	${OrIf} ${Silent}
		${GetOptions} $CMDLINE "/R" $0
		${IfNot} ${Errors}
			${GetOptions} $CMDLINE "/ARGS" $0
			Exec '"${APP}" $0'
		${EndIf}
	${EndIf}
FunctionEnd

Function un.onInit
	!insertmacro SetContext
FunctionEnd

!macro RemoveShortcut path
	!insertmacro IsShortcutTarget "${path}" "${APP}"
	Pop $0
	${If} $0 = 1
		!insertmacro UnpinShortcut "${path}"
		Delete "${path}"
	${EndIf}
!macroend

Section Uninstall
	!insertmacro WaitForApp
	SetOutPath "$TEMP"
	!insertmacro DeleteAppUserModelId
	!insertmacro RemoveShortcut "$DESKTOP\${PRODUCTNAME}.lnk"
	!insertmacro RemoveShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
	{{#each file_associations as |association|}}
	{{#each association.ext as |ext|}}
	ReadRegStr $0 HKCU "Software\Classes\\{{or association.name ext}}\shell\open\command" ""
	ReadRegStr $1 HKCU "Software\Classes\.{{ext}}" ""
	${If} $0 == '${OPENCOMMAND}'
	${AndIf} $1 == "{{or association.name ext}}"
		!insertmacro APP_UNASSOCIATE "{{ext}}" "{{or association.name ext}}"
		DeleteRegValue HKCU "Software\Classes\.{{ext}}" "{{or association.name ext}}_backup"
	${EndIf}
	{{/each}}
	{{/each}}
	{{#each deep_link_protocols as |protocol|}}
	ReadRegStr $0 HKCU "Software\Classes\\{{protocol}}\shell\open\command" ""
	${If} $0 == '${OPENCOMMAND}'
		DeleteRegKey HKCU "Software\Classes\\{{protocol}}"
	${EndIf}
	{{/each}}
	!insertmacro UPDATEFILEASSOC
	DeleteRegKey HKCU "${UNINSTKEY}"
	DeleteRegKey HKCU "${PRODUCTKEY}"
	DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"

	Delete "${APP}"
	{{#each resources}}
	Delete "$INSTDIR\\{{this.[1]}}"
	{{/each}}
	{{#each binaries}}
	Delete "$INSTDIR\\{{this}}"
	{{/each}}
	Delete "$INSTDIR\uninstall.exe"
	; Only remove empty directories. Keep profiles and all other user data.
	{{#each resources_ancestors}}
	RMDir "$INSTDIR\\{{this}}"
	{{/each}}
	RMDir "$INSTDIR"
SectionEnd
