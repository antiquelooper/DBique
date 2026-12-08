// Query history.
export const en = {
  "history.tip": "Show or hide the query history",
  "history.title": "History",
  "history.close": "Close history",
  "history.resize": "Resize history",
  "history.search": "Search statements",
  "history.database": "Database",
  "history.allDatabases": "All databases",
  "history.today": "Today",
  "history.yesterday": "Yesterday",
  "history.empty": "Nothing has been run on this connection yet.",
  "history.noMatch": "No statement matches.",
  "history.off":
    "History is off for this connection, so new statements are not recorded. Turn it on in the connection settings.",
  "history.offProduction":
    "Production connections never record query history: their statements carry real data.",
  "history.loadFailed": "Could not load the history: {message}",
  "history.failedRun": "Failed",
  "history.okRun": "Succeeded",
  "history.pick": "Click a statement to read it; double-click to insert it.",
  "history.copy": "Copy",
  "history.copied": "the statement",
  "history.insert": "Insert",
  "history.insertTip": "Insert at the cursor without running it (double-click)",
  "history.clear": "Clear history",
  "history.clearTitle": "Clear history?",
  "history.clearMessage":
    "All recorded statements of “{name}” will be deleted.",
  "history.clearConfirm": "Clear",
  "history.cleared": "History cleared",
  "history.record": "Record query history",
  "history.recordHint":
    "Keeps the statements run in this connection's query tabs on this computer, as plain text (the last 1000).",
  "history.recordProduction":
    "Production connections never record: their statements carry real data, and the history is kept as plain text.",
  "history.productionDeletes":
    "Saving deletes the {n} statements recorded for this connection so far.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "history.tip": "쿼리 히스토리 열기/닫기",
  "history.title": "히스토리",
  "history.close": "히스토리 닫기",
  "history.resize": "히스토리 너비 조절",
  "history.search": "문장 검색",
  "history.database": "데이터베이스",
  "history.allDatabases": "모든 데이터베이스",
  "history.today": "오늘",
  "history.yesterday": "어제",
  "history.empty": "이 커넥션에서 실행한 문장이 아직 없습니다.",
  "history.noMatch": "맞는 문장이 없습니다.",
  "history.off":
    "이 커넥션은 히스토리가 꺼져 있어 새 문장을 기록하지 않습니다. 커넥션 설정에서 켤 수 있습니다.",
  "history.offProduction":
    "Production 커넥션은 문장에 실제 데이터가 들어 있어 쿼리 히스토리를 기록하지 않습니다.",
  "history.loadFailed": "히스토리를 불러오지 못했습니다: {message}",
  "history.failedRun": "실패",
  "history.okRun": "성공",
  "history.pick":
    "문장을 클릭하면 전체를 보고, 더블클릭하면 에디터에 넣습니다.",
  "history.copy": "복사",
  "history.copied": "문장",
  "history.insert": "넣기",
  "history.insertTip": "실행하지 않고 커서 위치에 넣기 (더블클릭)",
  "history.clear": "히스토리 지우기",
  "history.clearTitle": "히스토리를 지울까요?",
  "history.clearMessage": "“{name}”에 기록된 문장을 모두 지웁니다.",
  "history.clearConfirm": "지우기",
  "history.cleared": "히스토리를 지웠습니다",
  "history.record": "쿼리 히스토리 기록",
  "history.recordHint":
    "이 커넥션의 쿼리 탭에서 실행한 문장을 이 컴퓨터에 평문으로 남깁니다(마지막 1000개).",
  "history.recordProduction":
    "Production 커넥션은 기록하지 않습니다. 문장에 실제 데이터가 들어 있고, 히스토리는 평문으로 저장되기 때문입니다.",
  "history.productionDeletes":
    "저장하면 이 커넥션에 지금까지 기록된 문장 {n}개가 삭제됩니다.",
};
