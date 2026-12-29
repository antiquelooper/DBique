// What a completion suggestion is, shown beside its name.
export const en = {
  "complete.table": "table",
  "complete.view": "view",
  "complete.sequence": "sequence",
  "complete.database": "database",
  "complete.function": "function",
  "complete.collection": "collection",
  "complete.dbMethod": "database method",
  "complete.collectionMethod": "collection method",
  "complete.cursorMethod": "cursor method",
  "complete.queryOp": "query operator",
  "complete.cmpOp": "comparison operator",
  "complete.updateOp": "update operator",
  "complete.stage": "pipeline stage",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "complete.table": "테이블",
  "complete.view": "뷰",
  "complete.sequence": "시퀀스",
  "complete.database": "데이터베이스",
  "complete.function": "함수",
  "complete.collection": "컬렉션",
  "complete.dbMethod": "데이터베이스 메서드",
  "complete.collectionMethod": "컬렉션 메서드",
  "complete.cursorMethod": "커서 메서드",
  "complete.queryOp": "쿼리 연산자",
  "complete.cmpOp": "비교 연산자",
  "complete.updateOp": "갱신 연산자",
  "complete.stage": "집계 단계",
};
