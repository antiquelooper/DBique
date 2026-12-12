// Running queries and showing their results.
export const en = {
  "run.run": "Run",
  "run.runTip": "Run the statement under the cursor, or the selection",
  "run.runAll": "Run all",
  "run.explain": "Explain current",
  "run.continueOnError": "Continue on errors",
  "run.stopTip": "Stop the running query",
  "run.explainOne": "Select a single statement to explain.",
  "run.explainNo":
    "Only SELECT, INSERT, UPDATE, DELETE, REPLACE and similar statements can be explained.",
  "run.formatFailed": "The query was left as it is: {error}",
  "run.formatDelimiter":
    "Text with DELIMITER lines cannot be formatted. Select the statements between them and format those.",

  "run.discardTitle": "Discard changes?",
  "run.discardMessage":
    "This tab has changes that were not applied. They will be lost.",
  "run.discardRun": "Discard and run",
  "run.discardPage": "Discard and continue",
  "run.discardSwitch": "Discard and switch",

  "run.hint": "Press {keys} to run the query, or the selected part of it.",
  "run.hintButton": "Click Run to run the query, or the selected part of it.",
  "run.running": "Running…",
  "run.ready": "Ready",
  "run.failed": "Failed",
  "run.cancelled": "Cancelled",
  "run.skipped": "Skipped",
  "run.ok": "OK",
  "run.executed": "Statement executed.",
  "run.executedAffected": "Statement executed, {n} rows affected.",
  "run.executedAffectedOne": "Statement executed, 1 row affected.",
  "run.row1": "{n} row",
  "run.rows": "{n} rows",
  "run.affected": "{n} affected",
  "run.ms": "{n} ms",
  "run.truncated": "Truncated: only the first {n} rows are shown",
  "run.editable": "Editable",
  "run.editableTip":
    "Double-click a cell to change it; Delete marks the selected rows. Nothing is saved until you apply.",
  "run.readOnly": "Read-only",
  "run.connReadOnly":
    "The connection is read-only, so its results cannot be edited",
  "run.statements": "{n} statements",
  "run.statementsOne": "1 statement",
  "run.failedN": "{n} failed",
  "run.rolledBack": "Transaction rolled back",
  "run.rolledBackNote":
    "A transaction was still open, so it was rolled back and its changes were not saved. Nothing carries over from one run to the next: run BEGIN through COMMIT together to keep them.",

  "run.results": "Results",
  "run.resultN": "Result {n}",
  "run.log": "Log",
  "run.logStatement": "Statement",
  "run.logResult": "Result",
  "run.logTime": "Time",
  "run.logMore": "Show more ({n} left)",

  "run.prevPage": "Previous page",
  "run.nextPage": "Next page",
  "run.page": "Page",
  "run.rowRange": "Rows {from}–{to}",
  "run.noRowsHere": "No rows on this page",
  "run.total": "{n} rows in all",
  "run.count": "Count",
  "run.countTip": "Count all rows of the statement (gives up after 30 seconds)",
  "run.counting": "Counting…",
  "run.pageSize": "Rows per page",
  "run.resizeResults": "Resize results",
  "run.sessionBound":
    "Paging, Count and Export are off: this result needs the script's own session (variables, temporary tables, prepared statements), which a new request would not have.",
  "run.defaultDb": "(default)",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "run.run": "실행",
  "run.runTip": "커서가 있는 문장이나 선택한 부분을 실행합니다",
  "run.runAll": "모두 실행",
  "run.explain": "현재 문장 EXPLAIN",
  "run.continueOnError": "오류가 나도 계속",
  "run.stopTip": "실행 중인 쿼리를 중지합니다",
  "run.explainOne": "EXPLAIN할 문장 하나만 선택하세요.",
  "run.explainNo":
    "SELECT, INSERT, UPDATE, DELETE, REPLACE 같은 문장만 EXPLAIN할 수 있습니다.",
  "run.formatFailed": "정렬하지 못해 쿼리를 그대로 두었습니다: {error}",
  "run.formatDelimiter":
    "DELIMITER 줄이 있으면 정렬할 수 없습니다. DELIMITER 줄 사이의 문장만 선택해서 정렬하세요.",

  "run.discardTitle": "변경 사항을 버릴까요?",
  "run.discardMessage":
    "이 탭에 적용하지 않은 변경 사항이 있습니다. 계속하면 변경 사항이 사라집니다.",
  "run.discardRun": "버리고 실행",
  "run.discardPage": "버리고 계속",
  "run.discardSwitch": "버리고 이동",

  "run.hint":
    "{keys} 키로 쿼리를 실행합니다. 일부를 선택하면 그 부분만 실행합니다.",
  "run.hintButton":
    "실행 버튼을 누르면 쿼리를 실행합니다. 일부를 선택하면 그 부분만 실행합니다.",
  "run.running": "실행 중…",
  "run.ready": "준비됨",
  "run.failed": "실패",
  "run.cancelled": "취소됨",
  "run.skipped": "건너뜀",
  "run.ok": "완료",
  "run.executed": "문장을 실행했습니다.",
  "run.executedAffected": "문장을 실행했습니다. {n}행이 영향을 받았습니다.",
  "run.executedAffectedOne": "문장을 실행했습니다. {n}행이 영향을 받았습니다.",
  "run.row1": "{n}행",
  "run.rows": "{n}행",
  "run.affected": "{n}행 변경됨",
  "run.ms": "{n} ms",
  "run.truncated": "결과가 많아 처음 {n}행만 보여 줍니다",
  "run.editable": "편집 가능",
  "run.editableTip":
    "셀을 더블클릭해 값을 고치고, Delete 키로 선택한 행을 삭제할 행으로 표시합니다. 적용하기 전에는 아무것도 저장되지 않습니다.",
  "run.readOnly": "읽기 전용",
  "run.connReadOnly": "읽기 전용 커넥션이라 결과를 편집할 수 없습니다",
  "run.statements": "문장 {n}개",
  "run.statementsOne": "문장 {n}개",
  "run.failedN": "{n}개 실패",
  "run.rolledBack": "트랜잭션 롤백됨",
  "run.rolledBackNote":
    "열린 채 남은 트랜잭션을 롤백해서 그 변경은 저장되지 않았습니다. 실행과 실행 사이에는 아무것도 이어지지 않으므로, 변경을 남기려면 BEGIN부터 COMMIT까지 한 번에 실행하세요.",

  "run.results": "결과",
  "run.resultN": "결과 {n}",
  "run.log": "로그",
  "run.logStatement": "문장",
  "run.logResult": "결과",
  "run.logTime": "시간",
  "run.logMore": "더 보기 ({n}개 남음)",

  "run.prevPage": "이전 페이지",
  "run.nextPage": "다음 페이지",
  "run.page": "페이지",
  "run.rowRange": "{from}–{to}행",
  "run.noRowsHere": "이 페이지에는 행이 없습니다",
  "run.total": "전체 {n}행",
  "run.count": "개수 세기",
  "run.countTip": "이 문장의 전체 행 수를 셉니다 (30초가 넘으면 중단합니다)",
  "run.counting": "세는 중…",
  "run.pageSize": "페이지당 행 수",
  "run.resizeResults": "결과 영역 높이 조절",
  "run.sessionBound":
    "이 결과는 스크립트 자체의 세션(변수, 임시 테이블, 준비된 문장)이 필요해서 페이지 이동, 개수 세기, 내보내기를 쓸 수 없습니다.",
  "run.defaultDb": "(기본)",
};
