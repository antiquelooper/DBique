// SQLite table tools: table info and its edit mode, new table, generate, count, empty, drop, rename.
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

  "sqlitetable.editTitle": "Edit columns and indexes",
  "sqlitetable.alterText":
    "Runs now, in one transaction: all of it or nothing.",
  "sqlitetable.altered": "Altered {table}",
  "sqlitetable.partialIndexTitle":
    "A partial index can only be kept or dropped",
  "sqlitetable.created": "Created table {table}",
  "sqlitetable.options": "Options",
  "sqlitetable.strictTip": "Values must match the column types",
  "sqlitetable.withoutRowidTip": "Stored by the primary key, which it needs",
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

  "sqlitetable.editTitle": "컬럼·인덱스 편집",
  "sqlitetable.alterText":
    "지금 한 트랜잭션으로 실행합니다. 전부 되거나 아무것도 안 바뀝니다.",
  "sqlitetable.altered": "{table} 테이블을 변경했습니다",
  "sqlitetable.partialIndexTitle":
    "부분 인덱스는 그대로 두거나 지울 수만 있습니다",
  "sqlitetable.created": "{table} 테이블을 만들었습니다",
  "sqlitetable.options": "옵션",
  "sqlitetable.strictTip": "값이 컬럼 타입과 맞아야 합니다",
  "sqlitetable.withoutRowidTip":
    "기본 키 순서로 저장합니다. 기본 키가 필요합니다",
};
