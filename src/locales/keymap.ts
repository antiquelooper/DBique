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
  "keymap.act.applyEdits": "고친 내용 검토 후 적용",
  "keymap.act.focusTree": "커넥션 트리 거르기",
  "keymap.act.help": "사용설명서 열기",
  "keymap.act.run": "커서가 있는 문장(또는 선택한 부분) 실행",
  "keymap.act.runAll": "모든 문장 실행",
  "keymap.act.explain": "커서가 있는 문장 Explain",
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
    "단축키를 누른 다음 새로 쓸 키를 누르세요. Esc는 취소, Backspace는 단축키 지우기입니다. 바로 적용됩니다.",
  "keymap.hintCommon":
    "모든 탭에서 동작합니다. 엔진 탭 안에서는 같은 키를 쓰면 그 엔진의 단축키가 먼저입니다.",
  "keymap.hintEngine":
    "{engine} 탭에서 동작하며, 같은 키를 쓰는 공통 단축키보다 먼저입니다.",
  "keymap.hintRedis":
    "Redis CLI 입력 줄에서 동작하며, 같은 키를 쓰는 공통 단축키보다 먼저입니다.",
  "keymap.press": "키를 누르세요…",
  "keymap.unassigned": "지정 안 됨",
  "keymap.change": "단축키 바꾸기: 누른 다음 새 키를 누르세요",
  "keymap.reset": "초기화",
  "keymap.resetTip": "기본값으로 ({keys})",
  "keymap.resetScope": "{scope} 초기화",
  "keymap.resetAll": "모든 단축키 초기화",

  "keymap.reserved":
    "{keys}은(는) 시스템이나 웹뷰가 쓰는 키라 사용할 수 없습니다.",
  "keymap.needsModifier":
    "{keys}만 쓰면 글자를 입력할 때 동작합니다. Ctrl이나 Alt(macOS는 Cmd나 Option)를 함께 쓰거나 F 키를 쓰세요.",
  "keymap.unusable": "단축키에 쓸 수 없는 키입니다.",
  "keymap.conflictSame": "{keys}은(는) 이미 {others}에 쓰고 있습니다.",
  "keymap.conflictOver":
    "{keys}은(는) {others}에도 쓰고 있습니다. {engine} 탭에서는 {engine} 단축키가 먼저입니다.",
  "keymap.swap": "서로 바꾸기",
  "keymap.swapTip": "“{other}”이(가) 이 동작의 이전 단축키({keys})를 가집니다",
  "keymap.clearOther": "다른 쪽 지우기",
  "keymap.keepBoth": "둘 다 두기",
  "keymap.cancel": "취소",

  "keymap.tipReview": "실행할 문장을 먼저 보여 줍니다",
  "keymap.tipHelp": "사용설명서",
};
