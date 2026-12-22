; DBique's installer and uninstaller are tauri's NSIS template with one page each that a person
; sees: the brand on the left, the choices and one button on the right. After that page each runs
; like the passive one the updater uses (progress only, closes by itself). The updater, `/P` and
; `/S` never show the pages and behave as before.

Var DBiqueChosen       ; 1 once the user pressed Install on the installer's page
Var DBiqueDir
Var DBiqueDesktop
Var DBiqueWantDesktop
Var DBiqueDeleteData
Var DBiqueFont
Var DBiqueIcon

; Consumed by the template's MUI_PAGE_WELCOME, the first page it declares.
!define MUI_PAGE_CUSTOMFUNCTION_SHOW DBiqueSetupShow
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DBiqueSetupLeave
; Expanded here, so it names this file's folder.
; rose.svg rendered on transparent at 48, 64, 96, 128, 192 and 256 px, as PNG frames.
!define DBIQUE_ROSE "${__FILEDIR__}\rose.ico"
; The progress pages are only seen for a moment: no "Show details" button on them.
ShowInstDetails nevershow
ShowUninstDetails nevershow

; The brand panel on the left of a welcome page. Drawn with controls, not MUI's sidebar bitmap:
; the dialog font sets the page size, so a bitmap gets stretched (blurry in Korean even at 100%).
!macro DBIQUE_BRAND_PANEL
  ShowWindow $mui.WelcomePage.Image ${SW_HIDE}
  ShowWindow $mui.WelcomePage.Text ${SW_HIDE}
  ; Opaque statics: a transparent label (NSD_CreateLabel) paints after its siblings and would
  ; cover them.
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES} 0 0 0 109u 100% ""
  Pop $1
  SetCtlColors $1 "" FCEED2
  ; The rose alone (rose.ico, transparent): the app icon's tile has a dark 1px fringe that shows
  ; on the cream. Loaded square at the control's width (dialog units make the control taller
  ; than wide in pixels).
  InitPluginsDir
  File /oname=$PLUGINSDIR\dbique.ico "${DBIQUE_ROSE}"
  nsDialogs::CreateControl STATIC ${__NSD_Icon_STYLE}|${SS_CENTERIMAGE} 0 27u 40u 55u 72u ""
  Pop $0
  SetCtlColors $0 "" FCEED2
  System::Call '*(i, i, i, i) p .r2'
  System::Call 'user32::GetClientRect(p r0, p r2)'
  System::Call '*$2(i, i, i .r3, i)'
  System::Free $2
  System::Call 'user32::LoadImage(p 0, t "$PLUGINSDIR\dbique.ico", i ${IMAGE_ICON}, i r3, i r3, i ${LR_LOADFROMFILE}) p .s'
  Pop $DBiqueIcon
  SendMessage $0 ${STM_SETICON} $DBiqueIcon 0
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES}|${SS_CENTER} 0 0 120u 109u 18u "${PRODUCTNAME}"
  Pop $0
  CreateFont $DBiqueFont "Segoe UI Semibold" 15 600
  SendMessage $0 ${WM_SETFONT} $DBiqueFont 1
  SetCtlColors $0 000000 FCEED2
  nsDialogs::CreateControl STATIC ${DEFAULT_STYLES} 0 47u 141u 15u 1u ""
  Pop $0
  SetCtlColors $0 "" 8D000D
  ; Controls created later sit lower in the z-order, so the panel goes under them only now.
  System::Call 'user32::SetWindowPos(p $1, p 1, i 0, i 0, i 0, i 0, i 0x13)'
!macroend

; Right of the panel: the page title (MUI's), one line of text, and the main button's label.
!macro DBIQUE_PAGE_TEXT TITLE TEXT BUTTON
  SendMessage $mui.WelcomePage.Title ${WM_SETTEXT} 0 "STR:${TITLE}"
  ${NSD_CreateLabel} 120u 42u 195u 20u "${TEXT}"
  Pop $0
  SetCtlColors $0 000000 FFFFFF
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:${BUTTON}"
!macroend

; Inserted among the page declarations, where the template's defines (PRODUCTNAME,
; MAINBINARYNAME) exist, so the page functions live here.
!macro NSIS_HOOK_PREFINISHPAGE
  Function DBiqueSetupShow
    ; The installer picks Korean or English from the OS (bundle.windows.nsis.languages).
    ${If} $LANGUAGE = 1042
      StrCpy $R0 "DBique 설치"
      StrCpy $R1 "설치할 폴더를 확인하고 설치를 누르세요. 설치가 끝나면 DBique가 열립니다."
      StrCpy $R2 "설치 폴더"
      StrCpy $R3 "찾아보기…"
      StrCpy $R4 "바탕 화면에 바로 가기 만들기"
      StrCpy $R5 "설치"
    ${Else}
      StrCpy $R0 "Install DBique"
      StrCpy $R1 "Check the folder, then click Install. DBique opens when it is done."
      StrCpy $R2 "Install folder"
      StrCpy $R3 "Browse…"
      StrCpy $R4 "Create a desktop shortcut"
      StrCpy $R5 "Install"
    ${EndIf}

    ; 0.3.0 was published as "github" and remembered its folder under that name.
    ${If} $CmdLineInstallDir == ""
      ReadRegStr $0 SHCTX "Software\github\${PRODUCTNAME}" ""
      ${IfThen} $0 != "" ${|} StrCpy $INSTDIR $0 ${|}
    ${EndIf}

    !insertmacro DBIQUE_BRAND_PANEL
    !insertmacro DBIQUE_PAGE_TEXT $R0 $R1 $R5
    ${NSD_CreateLabel} 120u 78u 195u 10u $R2
    Pop $0
    SetCtlColors $0 000000 FFFFFF
    ${NSD_CreateDirRequest} 120u 90u 146u 13u $INSTDIR
    Pop $DBiqueDir
    ${NSD_CreateBrowseButton} 270u 89u 45u 15u $R3
    Pop $0
    ${NSD_OnClick} $0 DBiqueBrowse
    ${NSD_CreateCheckbox} 120u 112u 195u 12u $R4
    Pop $DBiqueDesktop
    SetCtlColors $DBiqueDesktop 000000 FFFFFF
    ${NSD_Check} $DBiqueDesktop
  FunctionEnd

  Function DBiqueBrowse
    ${NSD_GetText} $DBiqueDir $0
    nsDialogs::SelectFolderDialog "" $0
    Pop $0
    ${If} $0 != error
      ; Like MUI's folder page: a picked parent folder gets the app's own folder inside it.
      StrLen $1 "${PRODUCTNAME}"
      IntOp $1 0 - $1
      StrCpy $1 $0 "" $1
      ${If} $1 != "${PRODUCTNAME}"
        StrCpy $1 $0 1 -1
        ${If} $1 == "\"
          StrCpy $0 "$0${PRODUCTNAME}"
        ${Else}
          StrCpy $0 "$0\${PRODUCTNAME}"
        ${EndIf}
      ${EndIf}
      ${NSD_SetText} $DBiqueDir $0
    ${EndIf}
  FunctionEnd

  Function DBiqueSetupLeave
    ${NSD_GetText} $DBiqueDir $0
    ${IfThen} $0 == "" ${|} Abort ${|}
    StrCpy $INSTDIR $0
    ${NSD_GetState} $DBiqueDesktop $DBiqueWantDesktop
    ${NSD_FreeIcon} $DBiqueIcon
    StrCpy $DBiqueChosen 1
    ; The rest skips its pages (reinstall choice, folder, finish) as in passive mode: an older
    ; version is installed over, the same version is removed first.
    StrCpy $PassiveMode 1
  FunctionEnd

  Function un.DBiqueByeShow
    ${If} $LANGUAGE = 1042
      StrCpy $R0 "DBique 제거"
      StrCpy $R1 "이 컴퓨터에서 DBique를 제거합니다. 연결과 설정은 남겨 두어, 다시 설치하면 이어서 쓸 수 있습니다."
      StrCpy $R2 "연결과 설정도 함께 지우기"
      StrCpy $R5 "제거"
    ${Else}
      StrCpy $R0 "Uninstall DBique"
      StrCpy $R1 "This removes DBique from this computer. Connections and settings stay, so a new install picks them up."
      StrCpy $R2 "Also delete connections and settings"
      StrCpy $R5 "Uninstall"
    ${EndIf}
    !insertmacro DBIQUE_BRAND_PANEL
    !insertmacro DBIQUE_PAGE_TEXT $R0 $R1 $R5
    ${NSD_CreateCheckbox} 120u 78u 195u 12u $R2
    Pop $DBiqueDesktop
    SetCtlColors $DBiqueDesktop 000000 FFFFFF
  FunctionEnd

  Function un.DBiqueByeLeave
    ${NSD_GetState} $DBiqueDesktop $DBiqueDeleteData
    ${NSD_FreeIcon} $DBiqueIcon
    ; Skips the template's confirm page (its own "Delete the application data" box is this one).
    StrCpy $PassiveMode 1
  FunctionEnd

  ; The uninstaller's page goes first. The finish page's PRE (SkipIfPassive) is defined already;
  ; set it aside for this page and put it back for the finish page that follows the hook.
  !undef MUI_PAGE_CUSTOMFUNCTION_PRE
  !define MUI_PAGE_CUSTOMFUNCTION_PRE un.SkipIfPassive
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW un.DBiqueByeShow
  !define MUI_PAGE_CUSTOMFUNCTION_LEAVE un.DBiqueByeLeave
  !insertmacro MUI_UNPAGE_WELCOME
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!macroend

; An update or a `/P` or `/S` install carries 0.3.0's remembered folder over (see above), so a
; custom folder does not get a second copy beside it. `/D=` still wins.
!macro NSIS_HOOK_PREINSTALL
  ${If} $DBiqueChosen != 1
  ${AndIf} $CmdLineInstallDir == ""
    ReadRegStr $0 SHCTX "Software\github\${PRODUCTNAME}" ""
    ${If} $0 != ""
    ${AndIf} $0 != $INSTDIR
      ; The template's SetOutPath already made the default folder; drop it if it is still empty.
      StrCpy $1 $INSTDIR
      StrCpy $INSTDIR $0
      SetOutPath $INSTDIR
      RMDir $1
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; The folder is now remembered under the new publisher; drop the old key, and its parent if empty.
  DeleteRegKey SHCTX "Software\github\${PRODUCTNAME}"
  DeleteRegKey /ifempty SHCTX "Software\github"
  ${If} $DBiqueChosen = 1
    ; Passive mode made the desktop shortcut; keep it only if the box was left checked.
    ${If} $DBiqueWantDesktop <> ${BST_CHECKED}
      Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Read by the template's uninstall section, which deletes the app data when it is 1.
  ${IfThen} $DBiqueDeleteData = ${BST_CHECKED} ${|} StrCpy $DeleteAppDataCheckboxState 1 ${|}
!macroend
