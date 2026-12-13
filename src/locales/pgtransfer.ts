// PostgreSQL export and CSV import.
export const en = {
  "pgtransfer.importConfirmText":
    "Insert the rows of {file} into {name}? One transaction, rolled back on the first error.",
  "pgtransfer.exportReadOnly":
    "Only a statement that just reads can be exported: the export runs it again.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "pgtransfer.importConfirmText":
    "{file}의 행을 {name}에 넣을까요? 한 트랜잭션으로 넣고 첫 오류에서 롤백합니다.",
  "pgtransfer.exportReadOnly":
    "읽기만 하는 문장만 내보낼 수 있습니다. 내보내기는 문장을 다시 실행합니다.",
};
