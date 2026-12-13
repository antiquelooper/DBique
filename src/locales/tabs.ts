// Workspace tabs (menu, list, saving) and the font settings (-07, -10, -11).
export const en = {
  "tabs.bar": "Tabs",
  "tabs.new": "New query tab",
  "tabs.all": "All tabs",
  "tabs.filter": "Filter tabs…",
  "tabs.noMatch": "No matching tabs",
  "tabs.closeTab": "Close {name}",
  "tabs.preview": "preview",
  "tabs.unknownPanel": "Unknown panel “{panel}”.",
  "tabs.noneOpen": "No open tabs.",
  "tabs.noneConn": "Select a connection in the sidebar, or create a new one.",

  "tabs.close": "Close",
  "tabs.closeOthers": "Close other tabs",
  "tabs.closeRight": "Close tabs to the right",
  "tabs.closeConn": "Close tabs of {name}",
  "tabs.closeAll": "Close all tabs",
  "tabs.pin": "Pin tab",
  "tabs.unpin": "Unpin tab",
  "tabs.reveal": "Reveal in sidebar",
  "tabs.rename": "Rename…",
  "tabs.duplicate": "Duplicate",
  "tabs.copyQuery": "Copy query",
  "tabs.queryWhat": "query",
  "tabs.queryName": "Query",
  "tabs.dbPick":
    "Default database: names without a database are looked up here",
  "tabs.dbPickRedis": "The database this tab's commands run in",
  "tabs.keepOpen": "Keep open",
  "tabs.reload": "Reload",
  "tabs.swapSides": "Swap sides",

  "tabs.renameTitle": "Rename tab",
  "tabs.renameLabel": "Tab name",
  "tabs.renameHint": "Leave it blank to use the default name.",

  "tabs.discardTitle": "Discard changes?",
  "tabs.discardOne":
    "This tab has changes that were not applied. They will be lost.",
  "tabs.discardMany": "{n} tabs have unapplied changes. They will be lost.",
  "tabs.discardClose": "Discard and close",

  "tabs.keepTitle": "Keep your tabs for next time?",
  "tabs.keepMessageOne":
    "1 tab is open. DBique can open it again, with its query text, the next time it starts.",
  "tabs.keepMessage":
    "{n} tabs are open. DBique can open them again, with their query text, the next time it starts.",
  "tabs.keepHint": "You can change this in Settings › Appearance.",
  "tabs.keepNever": "Never",
  "tabs.keepNot": "Not this time",
  "tabs.keepAlways": "Always",

  "tabs.restore": "Restore tabs on startup",
  "tabs.restoreAlways": "Always",
  "tabs.restoreAsk": "Ask",
  "tabs.restoreNever": "Never",
  "tabs.restoreHint":
    "Query text, databases, panels and key tabs are saved when the window closes. Results and unapplied edits are not.",

  "fonts.heading": "Font",
  "fonts.hint":
    "One font for the whole app. Blank keeps the default: an interface font for text and a monospace font for code.",
  "fonts.family": "Font family",
  "fonts.default": "Default",
  "fonts.monospace": "monospace",
  "fonts.proportional":
    "This is a proportional font: columns in the editor and the result grid may not line up.",
  "fonts.size.ui": "Interface (toolbar, tabs, dialogs)",
  "fonts.size.sidebar": "Sidebar",
  "fonts.size.editor": "Query editor",
  "fonts.size.results": "Results and key view",
  "fonts.size.ai": "AI panel",
  "fonts.sizeTitle": "Font size (px)",
  "fonts.reset": "Reset all fonts",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "tabs.bar": "탭",
  "tabs.new": "새 쿼리 탭",
  "tabs.all": "전체 탭 목록",
  "tabs.filter": "탭 검색…",
  "tabs.noMatch": "일치하는 탭이 없습니다",
  "tabs.closeTab": "{name} 닫기",
  "tabs.preview": "미리보기",
  "tabs.unknownPanel": "알 수 없는 패널입니다: “{panel}”",
  "tabs.noneOpen": "열린 탭이 없습니다.",
  "tabs.noneConn": "사이드바에서 커넥션을 고르거나 새로 만드세요.",

  "tabs.close": "닫기",
  "tabs.closeOthers": "다른 탭 닫기",
  "tabs.closeRight": "오른쪽 탭 닫기",
  "tabs.closeConn": "{name}의 탭 닫기",
  "tabs.closeAll": "모든 탭 닫기",
  "tabs.pin": "탭 고정",
  "tabs.unpin": "탭 고정 해제",
  "tabs.reveal": "사이드바에서 보기",
  "tabs.rename": "이름 바꾸기…",
  "tabs.duplicate": "복제",
  "tabs.copyQuery": "쿼리 복사",
  "tabs.queryWhat": "쿼리",
  "tabs.queryName": "쿼리",
  "tabs.dbPick":
    "기본 데이터베이스: 데이터베이스 없이 쓴 이름은 여기서 찾습니다",
  "tabs.dbPickRedis": "이 탭의 명령이 실행되는 데이터베이스",
  "tabs.keepOpen": "열어 두기",
  "tabs.reload": "다시 불러오기",
  "tabs.swapSides": "좌우 바꾸기",

  "tabs.renameTitle": "탭 이름 바꾸기",
  "tabs.renameLabel": "탭 이름",
  "tabs.renameHint": "비워 두면 기본 이름을 씁니다.",

  "tabs.discardTitle": "변경 사항을 버릴까요?",
  "tabs.discardOne":
    "이 탭에 적용하지 않은 변경 사항이 있습니다. 닫으면 사라집니다.",
  "tabs.discardMany":
    "탭 {n}개에 적용하지 않은 변경 사항이 있습니다. 닫으면 사라집니다.",
  "tabs.discardClose": "버리고 닫기",

  "tabs.keepTitle": "다음에 시작할 때 탭을 다시 열까요?",
  "tabs.keepMessageOne":
    "열린 탭 1개를 다음에 DBique를 시작할 때 쿼리 내용과 함께 다시 열 수 있습니다.",
  "tabs.keepMessage":
    "열린 탭 {n}개를 다음에 DBique를 시작할 때 쿼리 내용과 함께 다시 열 수 있습니다.",
  "tabs.keepHint": "설정 › 화면 모양에서 바꿀 수 있습니다.",
  "tabs.keepNever": "앞으로 안 함",
  "tabs.keepNot": "이번에는 안 함",
  "tabs.keepAlways": "항상",

  "tabs.restore": "시작할 때 탭 복원",
  "tabs.restoreAlways": "항상",
  "tabs.restoreAsk": "묻기",
  "tabs.restoreNever": "안 함",
  "tabs.restoreHint":
    "창을 닫을 때 쿼리 내용과 고른 데이터베이스, 패널 탭, 키 탭을 저장해 두었다가 다시 엽니다. 결과와 적용하지 않은 편집은 저장하지 않습니다.",

  "fonts.heading": "글꼴",
  "fonts.hint":
    "앱 전체에 같은 글꼴을 씁니다. 비워 두면 일반 글자는 기본 UI 글꼴로, 코드는 기본 고정폭 글꼴로 보입니다.",
  "fonts.family": "글꼴",
  "fonts.default": "기본",
  "fonts.monospace": "고정폭",
  "fonts.proportional":
    "가변폭 글꼴입니다. 에디터와 결과 표에서 열이 맞지 않을 수 있습니다.",
  "fonts.size.ui": "기본 UI (툴바, 탭, 대화 상자)",
  "fonts.size.sidebar": "사이드바",
  "fonts.size.editor": "쿼리 에디터",
  "fonts.size.results": "결과와 키 보기",
  "fonts.size.ai": "AI 패널",
  "fonts.sizeTitle": "글자 크기(px)",
  "fonts.reset": "글꼴 모두 초기화",
};
