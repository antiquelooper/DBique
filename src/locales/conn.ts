// Connections: the dialog, SSH tunnel, production protection, import and export, MONITOR guard.
export const en = {
  // Connection dialog
  "conn.dialog.new": "New connection",
  "conn.dialog.edit": "Edit {name}",
  "conn.field.name": "Name",
  "conn.field.folder": "Folder",
  "conn.field.root": "(root)",
  "conn.field.engine": "Engine",
  "conn.field.host": "Host",
  "conn.field.hostViaSsh": "DB host",
  "conn.field.port": "Port",
  "conn.field.username": "Username",
  "conn.field.password": "Password",
  "conn.field.database": "Database",
  "conn.hint.mysql": "Default schema (optional)",
  "conn.hint.postgres": "Blank: the database named after the user",
  "conn.hint.mongodb": "Database (optional)",
  "conn.hint.redis": "DB index, e.g. 0",
  "conn.hint.userOptional": "(optional)",
  "conn.field.file": "Database file",
  "conn.hint.file": "Path of the SQLite file",
  "conn.file.open": "Open…",
  "conn.file.openTip": "Pick an existing SQLite database file",
  "conn.file.new": "New…",
  "conn.file.newTip":
    "Create an empty SQLite database file (an existing file is used as it is, never emptied)",
  "conn.ssh.noSqlite":
    "A SQLite database is a file on this computer, so there is no server to tunnel to",
  "conn.password.keep": "Unchanged if empty",
  "conn.password.unset": "Not set",
  "conn.password.clear": "Clear stored password",
  "conn.tls": "Use TLS",
  "conn.tls.ca": "CA certificate",
  "conn.tls.caNone": "Default trusted roots",
  "conn.tls.caClear": "Clear",
  "conn.tls.skipVerify": "Skip certificate verification (unsafe)",
  "conn.tls.skipVerifyHint":
    "Any certificate and host name are accepted: the connection is encrypted, but anyone in between can pose as the server. Use only for testing.",
  "conn.srv": "SRV record (mongodb+srv)",
  "conn.test": "Test",
  "conn.testing": "Testing…",
  "conn.save": "Save",
  "conn.saving": "Saving…",
  "conn.testOk": "Connection succeeded.",

  // Production and read-only
  "conn.tab.general": "General",
  "conn.tab.ssh": "SSH",
  "conn.tab.options": "Options",
  "conn.protect.production": "Production",
  "conn.protect.productionHint":
    "Tags the connection PROD and asks before every write. MONITOR is refused.",
  "conn.protect.readOnly": "Read-only",
  "conn.protect.readOnlyHint":
    "Refuses every write, whatever the app asks for. MySQL and PostgreSQL sessions start read-only too.",
  "conn.badge.prod": "PROD",
  "conn.badge.prodTitle": "Production connection: writes ask first",
  "conn.badge.ro": "RO",
  "conn.badge.roTitle": "Read-only connection: writes are refused",
  "conn.badge.ssh": "SSH",
  "conn.badge.sshTitle": "Through the SSH tunnel {host}",
  "conn.write.title": "Write on {name}?",
  "conn.write.message":
    "{name} is a production connection and this changes data: {what}",
  "conn.write.more": "… and {n} more",
  "conn.write.run": "Run",
  "conn.write.apply": "Apply",
  "conn.write.actionMessage": "{name} is a production connection. {what}",
  "conn.write.warning": "{name} is a production connection.",
  "conn.write.applyEdits":
    "The edited cells and the deleted rows will be written.",
  "conn.write.alter": "The structure of {table} will change.",
  "conn.write.createTable": "The table {table} will be created.",
  "conn.write.createDb": "The database {name} will be created.",
  "conn.write.createCollection": "The collection {name} will be created.",
  "conn.write.copyCollection":
    "{from} will be copied to a new collection {to}.",
  "conn.write.importDocs":
    "Documents from a file will be imported into {name}.",
  "conn.write.createIndex": "An index will be created on {name}.",
  "conn.write.createKey": "The key {key} will be created.",
  "conn.write.renameKey": "The key {from} will be renamed to {to}.",
  "conn.write.copyKey": "The key {from} will be copied to {to} in db{db}.",
  "conn.write.moveKey": "The key {key} will be moved to db{db}.",
  "conn.write.keyTtl": "The expiry of the key {key} will change.",
  "conn.write.keyValue": "The value of the key {key} will change.",
  "conn.write.importKeys": "Keys from a file will be imported into db{db}.",
  "conn.write.publish": "A message will be published to {channel}.",

  // SSH tunnel
  "conn.ssh.use": "Connect through an SSH tunnel",
  "conn.ssh.useHint":
    "For a database behind an SSH server (a bastion). The DB host is then its address as seen from that server.",
  "conn.hint.hostViaSsh":
    "The database address as seen from the SSH server: 127.0.0.1 when it runs there.",
  "conn.ssh.host": "SSH host",
  "conn.ssh.user": "SSH user",
  "conn.ssh.auth": "Login",
  "conn.ssh.authPassword": "Password",
  "conn.ssh.authKey": "Private key",
  "conn.ssh.password": "SSH password",
  "conn.ssh.passphrase": "Key passphrase",
  "conn.ssh.secretKeep": "Leave empty to keep the stored secret",
  "conn.ssh.secretUnset": "Not set",
  "conn.ssh.passphraseOptional": "Only if the key is protected",
  "conn.ssh.secretClear": "Clear stored secret",
  "conn.ssh.keyFile": "Key file",
  "conn.ssh.keyNone": "No file chosen",
  "conn.ssh.choose": "Choose…",
  "conn.ssh.verify": "Verify host key",
  "conn.ssh.verifyHint":
    "Shows the server's fingerprint on the first connection for you to trust. If the key changes later, the connection is refused.",
  "conn.ssh.forget": "Forget",
  "conn.ssh.noTls":
    "The tunnel already encrypts the way to the SSH server, so TLS and SRV are off while it is on.",
  "conn.ssh.trustText":
    "The SSH server {host} presents this host key. Trust it? If you are unsure, compare it with the server's.",
  "conn.ssh.trust": "Trust",
  "conn.ssh.trustTitle": "Trust the SSH host key of {host}?",
  "conn.ssh.trustFailed": "Could not read the SSH host key",

  // Import and export
  "conn.menu.title": "More",
  "conn.menu.export": "Export connections…",
  "conn.menu.import": "Import connections…",
  "conn.export.busy": "Exporting connections…",
  "conn.export.failed": "Export failed",
  "conn.export.title": "Export connections",
  "conn.export.passphraseHelp":
    "The saved passwords (database, SSH password, key passphrase) are written into the file, encrypted with this passphrase. You need it to import the passwords again, and DBique cannot recover it.",
  "conn.export.passphrase": "Passphrase",
  "conn.export.confirm": "Confirm passphrase",
  "conn.export.next": "Choose file…",
  "conn.export.tooShort": "The passphrase must be at least 8 characters.",
  "conn.export.mismatch": "The two passphrases do not match.",
  "conn.export.done":
    "Exported {connections} connections and {folders} folders to {path}. Saved passwords are included, encrypted with your passphrase.",
  "conn.import.busy": "Reading the connections file…",
  "conn.import.failed": "Import failed",
  "conn.import.title": "Import connections",
  "conn.import.summary":
    "{added} new, {skipped} already here and skipped, {folders} new folders.",
  "conn.import.passwords":
    "The file has no passwords. Enter them in each connection before you connect.",
  "conn.import.sealed":
    "The file has saved passwords, encrypted with the passphrase typed when it was exported. Enter it to import the passwords too, or leave it empty to import the connections without passwords.",
  "conn.import.passphrase": "Passphrase",
  "conn.import.duplicate": "already exists",
  "conn.import.nothing": "Nothing new to import.",
  "conn.import.confirm": "Import",
  "conn.import.done":
    "Imported {added} connections ({skipped} skipped, {folders} new folders). Enter their passwords before you connect.",
  "conn.import.doneSecrets":
    "Imported {added} connections ({skipped} skipped, {folders} new folders). Saved passwords of {secrets} were restored; enter any others before you connect.",
  "conn.import.rejected":
    "{rejected} connections were imported without their passwords: the server in the file is not the one the passwords were saved for. The file was probably edited, so check those connections before you enter a password.",

  // MONITOR guard
  "conn.monitor.title": "Open Monitor on {name}?",
  "conn.monitor.message":
    "MONITOR echoes every command the server runs, with values that may be sensitive, and slows the server down. It stops by itself after 30 s or 5,000 lines.",
  "conn.monitor.open": "Open Monitor",
  "conn.monitor.refused":
    "MONITOR is refused on {name}, a production connection: it echoes every command the server runs and slows it down. Use another connection, or turn Production off in this connection's settings.",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "conn.dialog.new": "새 커넥션",
  "conn.dialog.edit": "{name} 수정",
  "conn.field.name": "이름",
  "conn.field.folder": "폴더",
  "conn.field.root": "(최상위)",
  "conn.field.engine": "엔진",
  "conn.field.host": "호스트",
  "conn.field.hostViaSsh": "DB 호스트",
  "conn.field.port": "포트",
  "conn.field.username": "사용자",
  "conn.field.password": "비밀번호",
  "conn.field.database": "데이터베이스",
  "conn.hint.mysql": "기본 스키마 (선택)",
  "conn.hint.postgres": "비우면 사용자 이름과 같은 데이터베이스",
  "conn.hint.mongodb": "데이터베이스 (선택)",
  "conn.hint.redis": "DB 번호, 예: 0",
  "conn.hint.userOptional": "(선택)",
  "conn.field.file": "데이터베이스 파일",
  "conn.hint.file": "SQLite 파일 경로",
  "conn.file.open": "열기…",
  "conn.file.openTip": "있는 SQLite 데이터베이스 파일을 고릅니다",
  "conn.file.new": "새로 만들기…",
  "conn.file.newTip":
    "빈 SQLite 데이터베이스 파일을 만듭니다 (같은 파일이 이미 있으면 비우지 않고 그대로 씁니다)",
  "conn.ssh.noSqlite":
    "SQLite 데이터베이스는 이 컴퓨터의 파일이라 터널로 접속할 서버가 없습니다",
  "conn.password.keep": "비워 두면 유지",
  "conn.password.unset": "설정 안 됨",
  "conn.password.clear": "저장된 비밀번호 지우기",
  "conn.tls": "TLS 사용",
  "conn.tls.ca": "CA 인증서",
  "conn.tls.caNone": "기본 신뢰 루트",
  "conn.tls.caClear": "지우기",
  "conn.tls.skipVerify": "인증서 검증 건너뛰기 (위험)",
  "conn.tls.skipVerifyHint":
    "인증서와 호스트 이름을 확인하지 않습니다. 연결은 암호화되지만 중간에서 누구든 서버로 위장할 수 있으니 테스트할 때만 쓰세요.",
  "conn.srv": "SRV 레코드 (mongodb+srv)",
  "conn.test": "테스트",
  "conn.testing": "테스트 중…",
  "conn.save": "저장",
  "conn.saving": "저장 중…",
  "conn.testOk": "접속에 성공했습니다.",

  "conn.tab.general": "일반",
  "conn.tab.ssh": "SSH",
  "conn.tab.options": "옵션",
  "conn.protect.production": "운영(Production)",
  "conn.protect.productionHint":
    "커넥션에 PROD 표시를 붙이고, 쓰기 작업은 매번 먼저 확인합니다. MONITOR는 실행할 수 없습니다.",
  "conn.protect.readOnly": "읽기 전용",
  "conn.protect.readOnlyHint":
    "앱에서 어떤 요청이 오든 쓰기는 모두 거부합니다. MySQL과 PostgreSQL은 세션도 읽기 전용으로 시작합니다.",
  "conn.badge.prod": "PROD",
  "conn.badge.prodTitle": "운영 커넥션: 쓰기 전에 확인",
  "conn.badge.ro": "RO",
  "conn.badge.roTitle": "읽기 전용 커넥션: 쓰기 불가",
  "conn.badge.ssh": "SSH",
  "conn.badge.sshTitle": "{host} SSH 터널로 접속",
  "conn.write.title": "{name}에 데이터를 쓸까요?",
  "conn.write.message":
    "{name}은(는) 운영 커넥션입니다. 다음 쿼리가 데이터를 바꿉니다: {what}",
  "conn.write.more": "… 외 {n}개",
  "conn.write.run": "실행",
  "conn.write.apply": "적용",
  "conn.write.actionMessage": "{name}은(는) 운영 커넥션입니다. {what}",
  "conn.write.warning": "{name}은(는) 운영 커넥션입니다.",
  "conn.write.applyEdits": "수정한 셀과 삭제한 행을 데이터베이스에 반영합니다.",
  "conn.write.alter": "{table}의 구조를 바꿉니다.",
  "conn.write.createTable": "{table} 테이블을 만듭니다.",
  "conn.write.createDb": "{name} 데이터베이스를 만듭니다.",
  "conn.write.createCollection": "{name} 컬렉션을 만듭니다.",
  "conn.write.copyCollection": "{from}을(를) 새 컬렉션 {to}(으)로 복사합니다.",
  "conn.write.importDocs": "파일의 문서를 {name}에 가져옵니다.",
  "conn.write.createIndex": "{name}에 인덱스를 만듭니다.",
  "conn.write.createKey": "{key} 키를 만듭니다.",
  "conn.write.renameKey": "{from} 키의 이름을 {to}(으)로 바꿉니다.",
  "conn.write.copyKey": "{from} 키를 db{db}의 {to}(으)로 복사합니다.",
  "conn.write.moveKey": "{key} 키를 db{db}로 옮깁니다.",
  "conn.write.keyTtl": "{key} 키의 만료 시간을 바꿉니다.",
  "conn.write.keyValue": "{key} 키의 값을 바꿉니다.",
  "conn.write.importKeys": "파일의 키를 db{db}에 가져옵니다.",
  "conn.write.publish": "{channel} 채널에 메시지를 발행합니다.",

  "conn.ssh.use": "SSH 터널로 접속",
  "conn.ssh.useHint":
    "데이터베이스가 SSH 서버(배스천) 뒤에 있을 때 씁니다. 이때 DB 호스트에는 SSH 서버에서 본 주소를 적습니다.",
  "conn.hint.hostViaSsh":
    "SSH 서버에서 본 데이터베이스 주소입니다. 데이터베이스가 SSH 서버에서 돌고 있으면 127.0.0.1을 적습니다.",
  "conn.ssh.host": "SSH 호스트",
  "conn.ssh.user": "SSH 사용자",
  "conn.ssh.auth": "로그인",
  "conn.ssh.authPassword": "비밀번호",
  "conn.ssh.authKey": "개인 키",
  "conn.ssh.password": "SSH 비밀번호",
  "conn.ssh.passphrase": "키 암호",
  "conn.ssh.secretKeep": "비워 두면 저장된 값을 유지합니다",
  "conn.ssh.secretUnset": "설정 안 됨",
  "conn.ssh.passphraseOptional": "키에 암호가 걸려 있을 때만",
  "conn.ssh.secretClear": "저장된 값 지우기",
  "conn.ssh.keyFile": "키 파일",
  "conn.ssh.keyNone": "선택한 파일 없음",
  "conn.ssh.choose": "찾아보기…",
  "conn.ssh.verify": "호스트 키 확인",
  "conn.ssh.verifyHint":
    "처음 접속할 때 서버 지문을 보여 주고 신뢰할지 묻습니다. 나중에 키가 바뀌면 접속을 거부합니다.",
  "conn.ssh.forget": "지우기",
  "conn.ssh.noTls":
    "SSH 서버까지는 터널이 이미 암호화하므로, 터널을 쓰는 동안에는 TLS와 SRV를 끕니다.",
  "conn.ssh.trustText":
    "SSH 서버 {host}의 호스트 키입니다. 신뢰할까요? 확실하지 않으면 서버에 등록된 키와 비교해 보세요.",
  "conn.ssh.trust": "신뢰",
  "conn.ssh.trustTitle": "{host}의 SSH 호스트 키를 신뢰할까요?",
  "conn.ssh.trustFailed": "SSH 호스트 키를 읽지 못했습니다",

  "conn.menu.title": "더 보기",
  "conn.menu.export": "커넥션 내보내기…",
  "conn.menu.import": "커넥션 가져오기…",
  "conn.export.busy": "커넥션을 내보내는 중…",
  "conn.export.failed": "내보내기에 실패했습니다",
  "conn.export.title": "커넥션 내보내기",
  "conn.export.passphraseHelp":
    "저장된 비밀번호(DB 비밀번호, SSH 비밀번호, 키 암호)는 이 암호로 암호화해 파일에 넣습니다. 나중에 비밀번호를 가져올 때 이 암호가 필요하며, 잊어버리면 DBique도 복구할 수 없습니다.",
  "conn.export.passphrase": "내보내기 암호",
  "conn.export.confirm": "암호 확인",
  "conn.export.next": "파일 선택…",
  "conn.export.tooShort": "암호는 8자 이상이어야 합니다.",
  "conn.export.mismatch": "두 암호가 일치하지 않습니다.",
  "conn.export.done":
    "커넥션 {connections}개와 폴더 {folders}개를 {path}에 내보냈습니다. 저장된 비밀번호도 입력한 암호로 암호화해 함께 넣었습니다.",
  "conn.import.busy": "커넥션 파일을 읽는 중…",
  "conn.import.failed": "가져오기에 실패했습니다",
  "conn.import.title": "커넥션 가져오기",
  "conn.import.summary":
    "새 커넥션 {added}개, 이미 있어서 건너뛸 커넥션 {skipped}개, 새 폴더 {folders}개",
  "conn.import.passwords":
    "파일에 비밀번호가 들어 있지 않습니다. 접속하기 전에 커넥션마다 비밀번호를 입력하세요.",
  "conn.import.sealed":
    "파일의 비밀번호는 내보낼 때 입력한 암호로 암호화되어 있습니다. 비밀번호까지 가져오려면 그 암호를 입력하세요. 비워 두면 비밀번호 없이 커넥션만 가져옵니다.",
  "conn.import.passphrase": "내보내기 암호",
  "conn.import.duplicate": "이미 있음",
  "conn.import.nothing": "새로 가져올 항목이 없습니다.",
  "conn.import.confirm": "가져오기",
  "conn.import.done":
    "커넥션 {added}개와 새 폴더 {folders}개를 가져오고, 이미 있는 {skipped}개는 건너뛰었습니다. 접속하기 전에 비밀번호를 입력하세요.",
  "conn.import.doneSecrets":
    "커넥션 {added}개와 새 폴더 {folders}개를 가져오고, 이미 있는 {skipped}개는 건너뛰었습니다. 커넥션 {secrets}개는 저장된 비밀번호도 복원했으니, 나머지는 접속하기 전에 비밀번호를 입력하세요.",
  "conn.import.rejected":
    "커넥션 {rejected}개는 비밀번호 없이 가져왔습니다. 파일에 적힌 서버가 비밀번호를 저장할 때의 서버와 다르기 때문입니다. 파일이 수정됐을 가능성이 높으니 비밀번호를 입력하기 전에 그 커넥션을 먼저 확인하세요.",

  "conn.monitor.title": "{name}에서 Monitor를 열까요?",
  "conn.monitor.message":
    "MONITOR는 서버가 실행하는 모든 명령을 값까지 그대로 보여 주므로 민감한 정보가 드러날 수 있고, 서버도 느려집니다. 30초가 지나거나 5,000줄이 쌓이면 저절로 멈춥니다.",
  "conn.monitor.open": "Monitor 열기",
  "conn.monitor.refused":
    "{name}은(는) 운영 커넥션이라 MONITOR를 실행할 수 없습니다. MONITOR는 서버가 실행하는 모든 명령을 보여 주고 서버를 느리게 합니다. 다른 커넥션을 쓰거나 이 커넥션 설정에서 운영(Production)을 끄세요.",
};
