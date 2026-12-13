// PostgreSQL result grid menu and result editing.
export const en = {
  "pgresults.notPlain": "Only a plain SELECT from one table can be edited",
  "pgresults.missing": "{name} no longer exists",
  "pgresults.view": "{name} is a view: its rows cannot be edited",
  "pgresults.matview":
    "{name} is a materialized view: its rows cannot be edited",
  "pgresults.foreign": "{name} is a foreign table: its rows cannot be edited",
  "pgresults.ambiguousColumn":
    "{column} is in the result twice, and PostgreSQL does not say which use of the table each is (a self join?)",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "pgresults.notPlain": "한 테이블을 그대로 읽는 SELECT만 편집할 수 있습니다",
  "pgresults.missing": "테이블({name})이 더는 없습니다",
  "pgresults.view": "뷰({name})는 편집할 수 없습니다",
  "pgresults.matview": "구체화된 뷰({name})는 편집할 수 없습니다",
  "pgresults.foreign": "외부 테이블({name})은 편집할 수 없습니다",
  "pgresults.ambiguousColumn":
    "{column}이(가) 결과에 두 번 있는데, PostgreSQL은 각각 테이블의 어느 쓰임인지 알려 주지 않습니다(자기 JOIN인가요?)",
};
