// SQLite table tools: table info, generate, count, empty, drop, rename.
export const en = {
  "sqlitetable.countRows": "Count rows",
  "sqlitetable.counting": "Counting rows of {name}…",
  "sqlitetable.counted": "{name}: {n} rows",
  "sqlitetable.countFailed": "Count failed",
  "sqlitetable.empty": "Empty table…",
  "sqlitetable.emptyTitle": "Empty table",
  "sqlitetable.emptyText":
    "Deletes every row of {name}; delete triggers run for each. Cannot be undone.",
  "sqlitetable.emptied": "Emptied {name}",
  "sqlitetable.emptyFailed": "Empty table failed",

  "sqlitetable.kindVirtual": "virtual table",
  "sqlitetable.pk": "PK",
  "sqlitetable.colNotNull": "Not null",
  "sqlitetable.generatedVirtual": "Generated (virtual)",
  "sqlitetable.generatedStored": "Generated (stored)",
  "sqlitetable.hidden": "Hidden",
  "sqlitetable.expression": "(expression)",
  "sqlitetable.colPartial": "Partial",
  "sqlitetable.colDefinition": "Definition",
  "sqlitetable.triggersHead": "Triggers ({n})",
  "sqlitetable.noTriggers": "No triggers.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "sqlitetable.countRows": "행 수 세기",
  "sqlitetable.counting": "{name}의 행을 세는 중…",
  "sqlitetable.counted": "{name}: {n}행",
  "sqlitetable.countFailed": "행 수를 세지 못했습니다",
  "sqlitetable.empty": "테이블 비우기…",
  "sqlitetable.emptyTitle": "테이블 비우기",
  "sqlitetable.emptyText":
    "{name}의 모든 행을 삭제합니다. 행마다 삭제 트리거가 실행됩니다. 되돌릴 수 없습니다.",
  "sqlitetable.emptied": "테이블을 비웠습니다: {name}",
  "sqlitetable.emptyFailed": "테이블을 비우지 못했습니다",

  "sqlitetable.kindVirtual": "가상 테이블",
  "sqlitetable.pk": "PK",
  "sqlitetable.colNotNull": "NOT NULL",
  "sqlitetable.generatedVirtual": "생성 (가상)",
  "sqlitetable.generatedStored": "생성 (저장)",
  "sqlitetable.hidden": "숨김",
  "sqlitetable.expression": "(식)",
  "sqlitetable.colPartial": "부분",
  "sqlitetable.colDefinition": "정의",
  "sqlitetable.triggersHead": "트리거 ({n})",
  "sqlitetable.noTriggers": "트리거가 없습니다.",
};
