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
    "find, aggregate, countDocuments, distinct 문장만 설명(explain)할 수 있습니다.",
  "mongoshell.noDocuments": "문서가 없습니다.",
  "mongoshell.docs": "문서 {n}개",
  "mongoshell.docs1": "문서 1개",
  "mongoshell.range": "{from} – {to}",
  "mongoshell.rangeOf": "{from} – {to} / 전체 {total}",
  "mongoshell.pageSize": "페이지당 문서",
  "mongoshell.estimateTip":
    "컬렉션 메타데이터로 어림한 값입니다. 정확한 개수를 보려면 필터를 쓰세요.",
  "mongoshell.atLeastTip":
    "세는 데 시간이 너무 오래 걸렸습니다. 이 개수 이상의 문서가 있습니다.",

  "mongoshell.authDb": "인증 데이터베이스",
  "mongoshell.authDbHint": "admin",
  "mongoshell.authDbTip":
    "사용자를 만든 데이터베이스입니다. 비워 두면 admin입니다.",
};
