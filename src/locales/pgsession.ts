// PostgreSQL notices and tab schema; kept sessions (MySQL, PostgreSQL, SQLite).
export const en = {
  "pgsession.noticesTip": "The server reported notices",
  "pgsession.noticesMoreOne": "1 more notice not shown",
  "pgsession.noticesMore": "{n} more notices not shown",
  "pgsession.lost":
    "The connection this tab kept is gone (lost, or ended by Stop). Its transaction, settings and temporary tables are gone; the tab goes on with a new connection.",
  "pgsession.lostChip": "Session lost",
  "pgsession.schemaPick":
    "Default schema: goes first in search_path for this tab's runs",
  "pgsession.keep": "Keep session",
  "pgsession.keepTip":
    "Run this tab on a connection of its own, so a transaction, settings and temporary tables carry over between runs",
  "pgsession.txn": "Transaction open",
  "pgsession.txnTip": "A transaction is open on this tab's connection",
  "pgsession.txnReadOnly":
    "A transaction is open on this tab's session: edits would run on another connection",
  "pgsession.commit": "Commit",
  "pgsession.rollback": "Rollback",
  "pgsession.commitWhat": "Commit the open transaction?",
  "pgsession.endTitle": "Roll back the transaction?",
  "pgsession.endMessage":
    "A transaction is open on this tab's connection. Ending the session rolls it back.",
  "pgsession.endMessageMany":
    "{n} tabs have a transaction open. Ending their sessions rolls them back.",
  "pgsession.endConfirm": "Roll back and end",
  "pgsession.losesOne": "A transaction open in a tab will be rolled back.",
  "pgsession.loses": "Transactions open in {n} tabs will be rolled back.",
  "pgsession.quitConfirm": "Roll back and quit",
  "pgsession.saveEndsOne":
    "Saving ends this connection's sessions: a tab has a transaction open, which is rolled back. Save again to go on.",
  "pgsession.saveEnds":
    "Saving ends this connection's sessions: {n} tabs have a transaction open, which is rolled back. Save again to go on.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "pgsession.noticesTip": "서버 알림이 있습니다",
  "pgsession.noticesMoreOne": "알림 1개는 표시하지 않음",
  "pgsession.noticesMore": "알림 {n}개는 표시하지 않음",
  "pgsession.lost":
    "이 탭이 유지하던 연결이 없어졌습니다(끊겼거나 중지로 끝남). 열려 있던 트랜잭션, 설정, 임시 테이블은 사라졌고, 탭은 새 연결로 이어집니다.",
  "pgsession.lostChip": "세션 잃음",
  "pgsession.schemaPick":
    "기본 스키마: 이 탭을 실행할 때 search_path 맨 앞에 놓입니다",
  "pgsession.keep": "연결 유지",
  "pgsession.keepTip":
    "이 탭을 전용 연결로 실행해 트랜잭션, 설정, 임시 테이블이 실행 사이에 이어집니다",
  "pgsession.txn": "트랜잭션 열림",
  "pgsession.txnTip": "이 탭의 연결에 트랜잭션이 열려 있습니다",
  "pgsession.txnReadOnly":
    "이 탭의 세션에 트랜잭션이 열려 있습니다: 수정은 다른 연결에서 실행됩니다",
  "pgsession.commit": "커밋",
  "pgsession.rollback": "롤백",
  "pgsession.commitWhat": "열려 있는 트랜잭션을 커밋할까요?",
  "pgsession.endTitle": "트랜잭션을 롤백할까요?",
  "pgsession.endMessage":
    "이 탭의 연결에 트랜잭션이 열려 있습니다. 세션을 끝내면 롤백됩니다.",
  "pgsession.endMessageMany":
    "{n}개 탭에 트랜잭션이 열려 있습니다. 세션을 끝내면 롤백됩니다.",
  "pgsession.endConfirm": "롤백하고 끝내기",
  "pgsession.losesOne": "탭 하나에 열려 있는 트랜잭션이 롤백됩니다.",
  "pgsession.loses": "{n}개 탭에 열려 있는 트랜잭션이 롤백됩니다.",
  "pgsession.quitConfirm": "롤백하고 종료",
  "pgsession.saveEndsOne":
    "저장하면 이 커넥션의 세션이 끝납니다: 탭 하나에 트랜잭션이 열려 있어 롤백됩니다. 계속하려면 다시 저장하세요.",
  "pgsession.saveEnds":
    "저장하면 이 커넥션의 세션이 끝납니다: {n}개 탭에 트랜잭션이 열려 있어 롤백됩니다. 계속하려면 다시 저장하세요.",
};
