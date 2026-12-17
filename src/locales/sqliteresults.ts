// SQLite result grid menu and result editing.
export const en = {
  "sqliteresults.notPlain": "Only a plain SELECT from one table can be edited",
  "sqliteresults.missing":
    "Only tables of the database file can be edited, not temporary or attached ones",
  "sqliteresults.view": "Rows read through a view cannot be edited",
  "sqliteresults.noRowid":
    "{name} has no primary key: add rowid to the SELECT to edit its rows",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "sqliteresults.notPlain":
    "한 테이블을 그대로 읽는 SELECT만 편집할 수 있습니다",
  "sqliteresults.missing":
    "데이터베이스 파일의 테이블만 편집할 수 있습니다(임시·ATTACH 테이블 제외)",
  "sqliteresults.view": "뷰로 읽은 행은 편집할 수 없습니다",
  "sqliteresults.noRowid":
    "{name}에는 기본 키가 없습니다. 편집하려면 SELECT에 rowid를 넣으세요",
};
