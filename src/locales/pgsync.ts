// PostgreSQL schema compare and sync; SQLite's sync uses the same dialog and notes. The sync
// dialog shares the `menus.sync*` and `cmp.*` texts with MySQL's.
export const en = {
  "pgsync.compare": "Compare with…",
  "pgsync.tabTitle": "{a} ↔ {b}",
  "pgsync.schema": "Schema",
  "pgsync.sequenceName": "sequence {table}",
  "pgsync.triggerName": "trigger {table}",
  "pgsync.confirmText":
    "Runs on {target} in one transaction. If a statement fails, nothing is changed.",
  "pgsync.rolledBack": "Nothing was changed: the transaction was rolled back.",
  "pgsync.notSynced":
    "Not synced: privileges, owners, comments, triggers, column order. A view dropped and created again loses its privileges.",
  "pgsync.stale":
    "{target} changed since it was compared. Reload the comparison and review again.",
  "pgsync.note.partition": "{side}: Partition {name} is left out.",
  "pgsync.note.partitioned": "{side}: Partitioned table {name} is left out.",
  "pgsync.note.foreignTable": "{side}: Foreign table {name} is left out.",
  "pgsync.note.indexUnreadable":
    "{side}: Index {name} has a definition the sync cannot read.",
  "pgsync.note.dropTable": "Dropping table {name} deletes its data.",
  "pgsync.note.dropColumn": "Dropping column {name} deletes its data.",
  "pgsync.note.recreateColumn":
    "Column {name} is dropped and added again: its data is lost.",
  "pgsync.note.addNotNull":
    "Column {name} is NOT NULL without a default: adding it fails when {table} has rows.",
  "pgsync.note.narrowType":
    "Changing {name} from {from} to {to} can lose or round values, and fails when one does not fit.",
  "pgsync.note.changeType":
    "Changing the type of {name} rewrites {table} and fails when a value does not convert.",
  "pgsync.note.dropConstraint": "Dropping constraint {name} of {table}.",
  "pgsync.note.dropIndex": "Dropping index {name} of {table}.",
  "pgsync.note.dropSequence": "Dropping sequence {name} loses its counter.",
  "pgsync.note.dropMatview":
    "Dropping materialized view {name} deletes its data.",
  "pgsync.note.dropView": "Dropping view {name}.",
  "pgsync.note.viewAgain":
    "{name} is dropped and created again, so B's privileges on it are lost.",
  "pgsync.note.viewsAgain":
    "Dropped and created again with it, losing B's privileges on them: {views}.",
  "pgsync.note.virtualTable": "{side}: Virtual table {name} is left out.",
  "pgsync.note.tableUnreadable": "{side}: Table {name} is left out: {reason}",
  "pgsync.note.dropTrigger": "Dropping trigger {name}.",
  "pgsync.note.notNull":
    "Column {name} becomes NOT NULL: applying fails when {table} holds NULL in it.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "pgsync.compare": "다른 스키마와 비교…",
  "pgsync.tabTitle": "{a} ↔ {b}",
  "pgsync.schema": "스키마",
  "pgsync.sequenceName": "시퀀스 {table}",
  "pgsync.triggerName": "트리거 {table}",
  "pgsync.confirmText":
    "{target}에서 한 트랜잭션으로 실행합니다. 한 문장이라도 실패하면 아무것도 바뀌지 않습니다.",
  "pgsync.rolledBack": "아무것도 바뀌지 않았습니다. 트랜잭션을 되돌렸습니다.",
  "pgsync.notSynced":
    "동기화하지 않음: 권한, 소유자, 주석, 트리거, 열 순서. 뷰를 지우고 다시 만들면 그 뷰의 권한이 사라집니다.",
  "pgsync.stale":
    "비교한 뒤 {target}이(가) 바뀌었습니다. 비교를 다시 불러와 검토하세요.",
  "pgsync.note.partition": "{side}: 파티션 {name}은(는) 비교하지 않습니다.",
  "pgsync.note.partitioned":
    "{side}: 파티션된 테이블 {name}은(는) 비교하지 않습니다.",
  "pgsync.note.foreignTable":
    "{side}: 외부 테이블 {name}은(는) 비교하지 않습니다.",
  "pgsync.note.indexUnreadable":
    "{side}: 인덱스 {name}의 정의를 읽을 수 없어 비교하지 않습니다.",
  "pgsync.note.dropTable": "테이블 {name}을(를) 삭제하면 데이터가 사라집니다.",
  "pgsync.note.dropColumn": "열 {name}을(를) 삭제하면 데이터가 사라집니다.",
  "pgsync.note.recreateColumn":
    "열 {name}을(를) 지우고 다시 만듭니다. 데이터가 사라집니다.",
  "pgsync.note.addNotNull":
    "열 {name}은(는) 기본값 없는 NOT NULL이라 {table}에 행이 있으면 추가에 실패합니다.",
  "pgsync.note.narrowType":
    "{name}의 타입을 {from}에서 {to}(으)로 바꾸면 값이 잘리거나 반올림될 수 있고, 맞지 않는 값이 있으면 실패합니다.",
  "pgsync.note.changeType":
    "{name}의 타입을 바꾸면 {table}을(를) 다시 쓰며, 변환되지 않는 값이 있으면 실패합니다.",
  "pgsync.note.dropConstraint": "{table}의 제약 {name}을(를) 삭제합니다.",
  "pgsync.note.dropIndex": "{table}의 인덱스 {name}을(를) 삭제합니다.",
  "pgsync.note.dropSequence":
    "시퀀스 {name}을(를) 삭제하면 카운터가 사라집니다.",
  "pgsync.note.dropMatview":
    "구체화된 뷰 {name}을(를) 삭제하면 데이터가 사라집니다.",
  "pgsync.note.dropView": "뷰 {name}을(를) 삭제합니다.",
  "pgsync.note.viewAgain":
    "{name}을(를) 지우고 다시 만들어서 B에서 그 뷰의 권한이 사라집니다.",
  "pgsync.note.viewsAgain":
    "함께 지우고 다시 만드는 뷰(B의 권한이 사라짐): {views}.",
  "pgsync.note.virtualTable":
    "{side}: 가상 테이블 {name}은(는) 비교하지 않습니다.",
  "pgsync.note.tableUnreadable":
    "{side}: 테이블 {name}은(는) 비교하지 않습니다: {reason}",
  "pgsync.note.dropTrigger": "트리거 {name}을(를) 삭제합니다.",
  "pgsync.note.notNull":
    "열 {name}이(가) NOT NULL이 됩니다. {table}에 NULL이 있으면 적용에 실패합니다.",
};
