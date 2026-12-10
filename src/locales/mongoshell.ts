// MongoDB shell syntax, paged documents and the auth database (-06, -07).
export const en = {
  "mongoshell.explainNo":
    "Only find, aggregate, countDocuments and distinct statements can be explained.",
  "mongoshell.noDocuments": "No documents.",
  "mongoshell.docs": "{n} documents",
  "mongoshell.docs1": "1 document",
  "mongoshell.range": "{from} – {to}",
  "mongoshell.rangeOf": "{from} – {to} of {total}",
  "mongoshell.pageSize": "Documents per page",
  "mongoshell.estimateTip":
    "An estimate from the collection's metadata. Use a filter for an exact count.",
  "mongoshell.atLeastTip":
    "Counting took too long: there are at least this many documents.",

  "mongoshell.authDb": "Auth database",
  "mongoshell.authDbHint": "admin",
  "mongoshell.authDbTip":
    "The database the user was created in. Leave empty for admin.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "mongoshell.explainNo":
    "find, aggregate, countDocuments, distinct 문장만 explain할 수 있습니다.",
  "mongoshell.noDocuments": "문서가 없습니다.",
  "mongoshell.docs": "문서 {n}개",
  "mongoshell.docs1": "문서 1개",
  "mongoshell.range": "{from} – {to}",
  "mongoshell.rangeOf": "{from} – {to} / 전체 {total}",
  "mongoshell.pageSize": "페이지당 문서 수",
  "mongoshell.estimateTip":
    "컬렉션 메타데이터로 추정한 값입니다. 필터를 지정하면 정확한 개수를 셉니다.",
  "mongoshell.atLeastTip":
    "개수를 세는 데 너무 오래 걸려 멈췄습니다. 문서가 적어도 이만큼은 있습니다.",

  "mongoshell.authDb": "인증 데이터베이스",
  "mongoshell.authDbHint": "admin",
  "mongoshell.authDbTip":
    "사용자를 만든 데이터베이스입니다. 비워 두면 admin을 씁니다.",
};
