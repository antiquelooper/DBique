// PostgreSQL dump and restore.
export const en = {
  "pgdump.schemas": "Schemas",
  "pgdump.allSchemas": "All schemas",
  "pgdump.selectedSchemas": "Selected schemas",
  "pgdump.noSchemas": "No schemas",
  "pgdump.partialHint":
    "Schemas left out are not included; tables that refer to them fail to restore.",
  "pgdump.ownersHint": "Owners and privileges are not included.",
  "pgdump.dataOnlyHint":
    "No DROP, CREATE, views, triggers or functions. Load it into tables that already exist.",
  "pgdump.created": "Created",
  "pgdump.dropped": "Dropped or emptied",
  "pgdump.loaded": "Rows added to",
  "pgdump.changed": "Changed",
  "pgdump.replica": "Skip triggers and foreign key checks while loading",
  "pgdump.replicaHint":
    "Needs a superuser. No DROP, CREATE, views or functions: load it into tables that exist.",
  "pgdump.outside": "Not run: psql commands, other databases, roles",
  "pgdump.nothing": "This file creates, drops, loads and changes nothing.",
  "pgdump.createdFirst": "Created first from the server's default template.",
  "pgdump.carryOffHint":
    "Off: stops at the first failure. The file is not one transaction, so earlier statements stay.",
  "pgdump.carryOnHint":
    "On: a refused statement is recorded and the restore goes on; the failures are listed at the end.",

  // What the backend words itself when a dump or restore cannot go on.
  "pgdump.stoppedAt": "Statement {n} failed: {message}",
  "pgdump.fileGone": "The file is no longer selected; pick it again",
  "pgdump.schemaGone": "Schema {name} does not exist; choose the schemas again",
  "pgdump.cannotOpen": "Cannot open {path}: {reason}",
  "pgdump.cannotRead": "Cannot read {path}: {reason}",
  "pgdump.cannotCreate": "Cannot create {path}: {reason}",
  "pgdump.cannotWrite": "Cannot write the file: {reason}",
  "pgdump.notUtf8": "The statement is not valid UTF-8",
  "pgdump.copyStops":
    "The restore stops here: the connection cannot go on after a COPY the server refused to start.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "pgdump.schemas": "스키마",
  "pgdump.allSchemas": "모든 스키마",
  "pgdump.selectedSchemas": "고른 스키마",
  "pgdump.noSchemas": "스키마 없음",
  "pgdump.partialHint":
    "빼 둔 스키마는 들어가지 않으므로, 그 스키마를 참조하는 테이블은 복원에 실패합니다.",
  "pgdump.ownersHint": "소유자와 권한은 들어가지 않습니다.",
  "pgdump.dataOnlyHint":
    "DROP, CREATE, 뷰, 트리거, 함수는 없습니다. 이미 있는 테이블에 불러오세요.",
  "pgdump.created": "만드는 것",
  "pgdump.dropped": "지우거나 비우는 것",
  "pgdump.loaded": "행을 넣는 테이블",
  "pgdump.changed": "바꾸는 것",
  "pgdump.replica": "불러오는 동안 트리거와 외래 키 검사 건너뛰기",
  "pgdump.replicaHint":
    "슈퍼유저가 필요합니다. DROP, CREATE, 뷰, 함수는 없으니 이미 있는 테이블에 불러오세요.",
  "pgdump.outside": "실행하지 않음: psql 명령, 다른 데이터베이스, 역할",
  "pgdump.nothing":
    "이 파일은 아무것도 만들거나 지우거나 넣거나 바꾸지 않습니다.",
  "pgdump.createdFirst": "서버의 기본 템플릿으로 먼저 만듭니다.",
  "pgdump.carryOffHint":
    "끔: 첫 실패에서 멈춥니다. 파일은 한 트랜잭션이 아니므로 앞선 문장은 그대로 남습니다.",
  "pgdump.carryOnHint":
    "켬: 거부된 문장은 기록하고 계속합니다. 실패한 문장은 끝에 목록으로 보여 줍니다.",
  "pgdump.stoppedAt": "문장 {n} 실패: {message}",
  "pgdump.fileGone": "선택한 파일이 더는 선택되어 있지 않습니다. 다시 고르세요",
  "pgdump.schemaGone": "스키마 {name}이(가) 없습니다. 스키마를 다시 고르세요",
  "pgdump.cannotOpen": "{path}을(를) 열 수 없습니다: {reason}",
  "pgdump.cannotRead": "{path}을(를) 읽을 수 없습니다: {reason}",
  "pgdump.cannotCreate": "{path}을(를) 만들 수 없습니다: {reason}",
  "pgdump.cannotWrite": "파일에 쓸 수 없습니다: {reason}",
  "pgdump.notUtf8": "문장이 올바른 UTF-8이 아닙니다",
  "pgdump.copyStops":
    "복원은 여기서 멈춥니다. 서버가 시작을 거부한 COPY 뒤에는 연결을 이어 쓸 수 없습니다.",
};
