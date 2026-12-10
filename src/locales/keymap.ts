// Keyboard shortcuts: the Settings > Keyboard section and the action names.
export const en = {
  "keymap.act.closeTab": "Close tab",
  "keymap.act.reopenTab": "Reopen closed tab",
  "keymap.act.history": "Show or hide the query history",
  "keymap.act.findResults": "Find in results",
  "keymap.act.applyEdits": "Review and apply result edits",
  "keymap.act.focusTree": "Filter the connection tree",
  "keymap.act.help": "Open the user manual",
  "keymap.act.run": "Run the current statement, or the selection",
  "keymap.act.runAll": "Run all statements",
  "keymap.act.explain": "Explain the current statement",
  "keymap.act.stop": "Stop the running query",
  "keymap.act.format": "Format query",
  "keymap.act.redisRun": "Run the line",
  "keymap.act.redisNewline": "Add a line",
  "keymap.act.redisPrev": "Previous command",
  "keymap.act.redisNext": "Next command",
  "keymap.act.redisSearch": "Search the command history",
  "keymap.act.redisComplete": "Complete a command or key",
  "keymap.act.redisClear": "Clear the screen",

  "keymap.scope": "Shortcuts for",
  "keymap.scopeCommon": "Common",
  "keymap.hint":
    "Click a shortcut, then press the new keys. Esc cancels, Backspace removes the shortcut. Changes apply at once.",
  "keymap.hintCommon":
    "These work in every tab. Inside an engine's tabs, that engine's own shortcut wins when both use the same keys.",
  "keymap.hintEngine":
    "These work in {engine} tabs and win over a Common shortcut that uses the same keys.",
  "keymap.hintRedis":
    "These work in the Redis CLI input and win over a Common shortcut that uses the same keys.",
  "keymap.press": "Press keys…",
  "keymap.unassigned": "Unassigned",
  "keymap.change": "Change the shortcut: click, then press the new keys",
  "keymap.reset": "Reset",
  "keymap.resetTip": "Back to the default ({keys})",
  "keymap.resetScope": "Reset {scope}",
  "keymap.resetAll": "Reset all shortcuts",

  "keymap.reserved":
    "{keys} is reserved by the system or the web view and cannot be used.",
  "keymap.needsModifier":
    "{keys} would trigger while you type. Add Ctrl or Alt (Cmd or Option on macOS), or use an F key.",
  "keymap.unusable": "That key cannot be used in a shortcut.",
  "keymap.conflictSame": "{keys} is already used by {others}.",
  "keymap.conflictOver":
    "{keys} is also used by {others}. The {engine} shortcut wins in {engine} tabs.",
  "keymap.swap": "Swap",
  "keymap.swapTip": "“{other}” gets this action's old shortcut ({keys})",
  "keymap.clearOther": "Clear the other",
  "keymap.keepBoth": "Keep both",
  "keymap.cancel": "Cancel",

  "keymap.tipReview": "Shows what will run first",
  "keymap.tipHelp": "User manual",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "keymap.act.closeTab": "탭 닫기",
  "keymap.act.reopenTab": "닫은 탭 다시 열기",
  "keymap.act.history": "쿼리 히스토리 열기/닫기",
  "keymap.act.findResults": "결과에서 찾기",
  "keymap.act.applyEdits": "결과 편집 내용 검토 후 적용",
  "keymap.act.focusTree": "커넥션 트리 필터",
  "keymap.act.help": "사용 설명서 열기",
  "keymap.act.run": "커서가 있는 문장(또는 선택한 부분) 실행",
  "keymap.act.runAll": "모든 문장 실행",
  "keymap.act.explain": "커서가 있는 문장 EXPLAIN",
  "keymap.act.stop": "실행 중인 쿼리 중지",
  "keymap.act.format": "쿼리 정렬",
  "keymap.act.redisRun": "한 줄 실행",
  "keymap.act.redisNewline": "줄바꿈",
  "keymap.act.redisPrev": "이전 명령",
  "keymap.act.redisNext": "다음 명령",
  "keymap.act.redisSearch": "명령 기록 검색",
  "keymap.act.redisComplete": "명령/키 자동 완성",
  "keymap.act.redisClear": "화면 지우기",

  "keymap.scope": "단축키 대상",
  "keymap.scopeCommon": "공통",
  "keymap.hint":
    "단축키를 클릭한 다음 새 키를 누르세요. Esc를 누르면 취소하고, Backspace를 누르면 단축키를 지웁니다. 바꾸면 바로 적용됩니다.",
  "keymap.hintCommon":
    "모든 탭에서 동작합니다. 엔진 탭에서 같은 키를 쓰는 엔진 단축키가 있으면 그쪽이 우선합니다.",
  "keymap.hintEngine":
    "{engine} 탭에서 동작하며, 같은 키를 쓰는 공통 단축키보다 우선합니다.",
  "keymap.hintRedis":
    "Redis CLI 입력 줄에서 동작하며, 같은 키를 쓰는 공통 단축키보다 우선합니다.",
  "keymap.press": "키를 누르세요…",
  "keymap.unassigned": "지정 안 됨",
  "keymap.change": "클릭한 다음 새 키를 눌러 단축키를 바꿉니다",
  "keymap.reset": "초기화",
  "keymap.resetTip": "기본값({keys})으로 되돌리기",
  "keymap.resetScope": "{scope} 초기화",
  "keymap.resetAll": "모든 단축키 초기화",

  "keymap.reserved":
    "{keys}은(는) 시스템이나 웹뷰가 쓰는 키라 사용할 수 없습니다.",
  "keymap.needsModifier":
    "{keys}만으로는 글자를 입력할 때도 실행됩니다. Ctrl이나 Alt(macOS는 Cmd나 Option)를 함께 누르거나 F 키를 쓰세요.",
  "keymap.unusable": "단축키에 쓸 수 없는 키입니다.",
  "keymap.conflictSame": "{keys}은(는) 이미 {others}에 지정되어 있습니다.",
  "keymap.conflictOver":
    "{keys}은(는) {others}에도 지정되어 있습니다. {engine} 탭에서는 {engine} 단축키가 우선합니다.",
  "keymap.swap": "서로 바꾸기",
  "keymap.swapTip": "“{other}”에 이 동작의 원래 단축키({keys})를 지정합니다",
  "keymap.clearOther": "다른 쪽 지우기",
  "keymap.keepBoth": "둘 다 유지",
  "keymap.cancel": "취소",

  "keymap.tipReview": "실행할 문장을 먼저 보여 줍니다",
  "keymap.tipHelp": "사용 설명서",
};
