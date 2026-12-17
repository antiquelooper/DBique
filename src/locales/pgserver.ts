// PostgreSQL server info, activity and notifications.
export const en = {
  // Menus
  "pgserver.activity": "Activity",
  "pgserver.notifications": "Notifications",
  "pgserver.notifyTab": "Notifications · {conn}/{db}",

  // Server info
  "pgserver.connections": "Connections / max",
  "pgserver.databases": "Databases",
  "pgserver.totalSize": "{size} in all",
  "pgserver.settingsCount": "Settings ({n})",
  "pgserver.databasesCount": "Databases ({n})",
  "pgserver.search": "Search names and values",
  "pgserver.colSize": "Size",
  "pgserver.noAccess": "This user may not connect to it",
  "pgserver.truncated": "Settings are cut at 2000.",
  "pgserver.databasesTruncated": "Databases are cut at 1000.",

  // Activity
  "pgserver.hideIdle": "Hide idle",
  "pgserver.activityTruncated": "First {n} connections only.",
  "pgserver.colDatabase": "Database",
  "pgserver.colApp": "Application",
  "pgserver.colClient": "Client",
  "pgserver.colWait": "Waiting on",
  "pgserver.colStarted": "Query start",
  "pgserver.colQuery": "Query",
  "pgserver.own": "A DBique connection",
  "pgserver.serverProcess": "A server process, not a client connection",
  "pgserver.cancel": "Cancel query",
  "pgserver.terminate": "Terminate",
  "pgserver.cancelTitle": "pg_cancel_backend({pid}): stops the statement only",
  "pgserver.terminateTitle":
    "pg_terminate_backend({pid}): closes the connection",
  "pgserver.cancelText":
    "Stops the running statement of backend {pid} ({user}). Its connection stays open.",
  "pgserver.terminateText":
    "Closes the connection of backend {pid} ({user}). Its open transaction is rolled back.",
  "pgserver.cancelled": "Cancelled the query of {pid}",
  "pgserver.terminated": "Terminated connection {pid}",
  "pgserver.none": "No connections.",

  // Notifications
  "pgserver.channels": "Channels",
  "pgserver.channelsPlaceholder":
    'Channels, comma separated; quote a name with a comma: orders, "a,b"',
  "pgserver.listen": "Listen",
  "pgserver.stopListening": "Stop",
  "pgserver.hidden": "Stopped: tab hidden. Listen again to continue",
  "pgserver.running":
    "Own connection to {db}. {total} notifications so far, newest {keep} kept. Stops after {minutes} min.",
  "pgserver.stoppedStatus": "{reason}. {n} notifications.",
  "pgserver.notListening": "Not listening.",
  "pgserver.waiting": "Waiting for notifications…",
  "pgserver.listenToSee": "Listen to see notifications.",
  "pgserver.notifyTo": "Channel to notify",
  "pgserver.channel": "Channel",
  "pgserver.payload": "Payload",
  "pgserver.notify": "Notify",
  "pgserver.sent": "Notified {channel}",
  "pgserver.notifyWhat": "A notification will be sent on {channel}.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "pgserver.activity": "활동",
  "pgserver.notifications": "알림",
  "pgserver.notifyTab": "알림 · {conn}/{db}",

  "pgserver.connections": "연결 / 최대",
  "pgserver.databases": "데이터베이스",
  "pgserver.totalSize": "합계 {size}",
  "pgserver.settingsCount": "설정 ({n})",
  "pgserver.databasesCount": "데이터베이스 ({n})",
  "pgserver.search": "이름과 값 검색",
  "pgserver.colSize": "크기",
  "pgserver.noAccess": "이 사용자는 접속할 수 없습니다",
  "pgserver.truncated": "설정은 2000개까지만 보입니다.",
  "pgserver.databasesTruncated": "데이터베이스는 1000개까지만 보입니다.",

  "pgserver.hideIdle": "대기 중 숨기기",
  "pgserver.activityTruncated": "처음 {n}개 연결만 보입니다.",
  "pgserver.colDatabase": "데이터베이스",
  "pgserver.colApp": "애플리케이션",
  "pgserver.colClient": "클라이언트",
  "pgserver.colWait": "대기 중인 대상",
  "pgserver.colStarted": "쿼리 시작",
  "pgserver.colQuery": "쿼리",
  "pgserver.own": "DBique 연결",
  "pgserver.serverProcess":
    "서버의 내부 프로세스이며 클라이언트 연결이 아닙니다",
  "pgserver.cancel": "쿼리 취소",
  "pgserver.terminate": "연결 끊기",
  "pgserver.cancelTitle": "pg_cancel_backend({pid}): 실행 중인 문장만 멈춥니다",
  "pgserver.terminateTitle": "pg_terminate_backend({pid}): 연결을 닫습니다",
  "pgserver.cancelText":
    "백엔드 {pid}({user})의 실행 중인 문장을 멈춥니다. 연결은 그대로 남습니다.",
  "pgserver.terminateText":
    "백엔드 {pid}({user})의 연결을 닫습니다. 열려 있는 트랜잭션은 롤백됩니다.",
  "pgserver.cancelled": "{pid}의 쿼리를 취소했습니다",
  "pgserver.terminated": "연결 {pid}을(를) 끊었습니다",
  "pgserver.none": "연결이 없습니다.",

  "pgserver.channels": "채널",
  "pgserver.channelsPlaceholder":
    '채널을 쉼표로 구분, 쉼표가 든 이름은 따옴표로: orders, "a,b"',
  "pgserver.listen": "듣기",
  "pgserver.stopListening": "중지",
  "pgserver.hidden": "중지됨: 탭이 숨겨졌습니다. 계속하려면 다시 시작하세요",
  "pgserver.running":
    "{db}에 전용 연결. 지금까지 알림 {total}개, 최신 {keep}개 보관. {minutes}분 뒤 멈춥니다.",
  "pgserver.stoppedStatus": "{reason}. 알림 {n}개.",
  "pgserver.notListening": "듣고 있지 않습니다.",
  "pgserver.waiting": "알림을 기다리는 중…",
  "pgserver.listenToSee": "듣기를 시작하면 알림이 보입니다.",
  "pgserver.notifyTo": "알림을 보낼 채널",
  "pgserver.channel": "채널",
  "pgserver.payload": "내용",
  "pgserver.notify": "보내기",
  "pgserver.sent": "{channel}에 알림을 보냈습니다",
  "pgserver.notifyWhat": "{channel} 채널로 알림을 보냅니다.",
};
