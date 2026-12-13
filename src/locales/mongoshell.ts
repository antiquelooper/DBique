// MongoDB shell syntax, paged documents and the auth database (-06, -07).
export const en = {
  "mongoshell.explainNo":
    "Only find, aggregate, countDocuments and distinct can be explained.",
  "mongoshell.noDocuments": "No documents.",
  "mongoshell.docs": "{n} documents",
  "mongoshell.docs1": "1 document",
  "mongoshell.range": "{from} – {to}",
  "mongoshell.rangeOf": "{from} – {to} of {total}",
  "mongoshell.pageSize": "Documents per page",
  "mongoshell.estimateTip": "Estimate. Use a filter for an exact count.",
  "mongoshell.atLeastTip": "Counting timed out: at least this many.",

  "mongoshell.authDb": "Auth database",
  "mongoshell.authDbHint": "admin",
  "mongoshell.authDbTip": "Where the user was created. Empty: admin.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "mongoshell.explainNo":
    "find, aggregate, countDocuments, distinct만 explain할 수 있습니다.",
  "mongoshell.noDocuments": "문서가 없습니다.",
  "mongoshell.docs": "문서 {n}개",
  "mongoshell.docs1": "문서 1개",
  "mongoshell.range": "{from} – {to}",
  "mongoshell.rangeOf": "{from} – {to} / 전체 {total}",
  "mongoshell.pageSize": "페이지당 문서 수",
  "mongoshell.estimateTip": "추정치입니다. 필터를 쓰면 정확한 개수를 셉니다.",
  "mongoshell.atLeastTip": "시간 초과로 멈췄습니다. 최소 이만큼 있습니다.",

  "mongoshell.authDb": "인증 데이터베이스",
  "mongoshell.authDbHint": "admin",
  "mongoshell.authDbTip": "사용자를 만든 데이터베이스. 비우면 admin.",
};
