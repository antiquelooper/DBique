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
  "conn.hint.mongodb": "Database (optional)",
  "conn.hint.redis": "DB index, e.g. 0",
  "conn.hint.userOptional": "(optional)",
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
    "Tabs and the status bar turn red, the tree shows PROD, and every write asks first. MONITOR is refused.",
  "conn.protect.readOnly": "Read-only",
  "conn.protect.readOnlyHint":
    "Refuses every write, whatever the app asks for. MySQL sessions start READ ONLY.",
  "conn.badge.prod": "PROD",
  "conn.badge.prodTitle": "Production connection: writes ask first",
  "conn.badge.ro": "RO",
  "conn.badge.roTitle": "Read-only connection: writes are refused",
  "conn.badge.ssh": "SSH",
  "conn.badge.sshTitle": "Through the SSH tunnel {host}",
  "conn.write.title": "Write on {name}?",
  "conn.write.message":
    "{name} is a production connection and this changes data: {what}",
  "conn.write.run": "Run",
  "conn.write.apply": "Apply",
  "conn.write.actionMessage": "{name} is a production connection. {what}",
  "conn.write.applyEdits":
    "The edited cells and the deleted rows will be written.",
  "conn.write.alter": "The structure of {table} will change.",
  "conn.write.createTable": "The table {table} will be created.",

  // SSH tunnel
  "conn.ssh.use": "Connect through an SSH tunnel",
  "conn.ssh.useHint":
    "For a database behind an SSH server (a bastion). The DB host on the General tab is then its address as seen from that server.",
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
  "conn.ssh.verify": "Verify",
  "conn.ssh.hostKey": "Host key",
  "conn.ssh.hostKeyNone": "You are asked on the first connection",
  "conn.ssh.forget": "Forget",
  "conn.ssh.noTls":
    "The tunnel already encrypts the way to the SSH server, so TLS and SRV are off while it is on.",
  "conn.ssh.trustText":
    "The SSH server {host} presents this host key. Trust it? If you are unsure, compare it with the server's.",
  "conn.ssh.trust": "Trust",
  "conn.ssh.trustTitle": "Trust the SSH host key of {host}?",
  "conn.ssh.trustFailed": "Could not read the SSH host key",

  // Import and export
  "conn.menu.title": "Import and export connections",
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
  "conn.hint.mongodb": "데이터베이스 (선택)",
  "conn.hint.redis": "DB 번호, 예: 0",
  "conn.hint.userOptional": "(선택)",
  "conn.password.keep": "비워 두면 유지",
  "conn.password.unset": "설정 안 됨",
  "conn.password.clear": "저장된 비밀번호 지우기",
  "conn.tls": "TLS 사용",
  "conn.tls.ca": "CA 인증서",
  "conn.tls.caNone": "기본 신뢰 루트",
  "conn.tls.caClear": "지우기",
  "conn.tls.skipVerify": "인증서 검증 건너뛰기 (위험)",
  "conn.tls.skipVerifyHint":
    "어떤 인증서와 호스트 이름도 받아들입니다. 연결은 암호화되지만 중간에서 누구나 서버인 척할 수 있습니다. 테스트에만 쓰세요.",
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
    "탭과 상태 줄이 붉게 바뀌고, 트리에 PROD가 표시되며, 쓰기 전에 항상 확인합니다. MONITOR는 거부합니다.",
  "conn.protect.readOnly": "읽기 전용",
  "conn.protect.readOnlyHint":
    "앱이 무엇을 요청해도 쓰기를 모두 거부합니다. MySQL 세션은 READ ONLY로 시작합니다.",
  "conn.badge.prod": "PROD",
  "conn.badge.prodTitle": "운영 커넥션: 쓰기 전에 확인합니다",
  "conn.badge.ro": "RO",
  "conn.badge.roTitle": "읽기 전용 커넥션: 쓰기를 거부합니다",
  "conn.badge.ssh": "SSH",
  "conn.badge.sshTitle": "SSH 터널 {host}을(를) 거칩니다",
  "conn.write.title": "{name}에 쓸까요?",
  "conn.write.message":
    "{name}은(는) 운영 커넥션이고, 이 작업은 데이터를 바꿉니다: {what}",
  "conn.write.run": "실행",
  "conn.write.apply": "적용",
  "conn.write.actionMessage": "{name}은(는) 운영 커넥션입니다. {what}",
  "conn.write.applyEdits": "고친 셀과 지운 행이 데이터베이스에 쓰입니다.",
  "conn.write.alter": "{table}의 구조가 바뀝니다.",
  "conn.write.createTable": "{table} 테이블이 만들어집니다.",

  "conn.ssh.use": "SSH 터널로 접속",
  "conn.ssh.useHint":
    "데이터베이스가 SSH 서버(배스천) 뒤에 있을 때 씁니다. 그러면 일반 탭의 DB 호스트는 그 서버에서 본 주소입니다.",
  "conn.hint.hostViaSsh":
    "SSH 서버에서 본 데이터베이스 주소입니다. 데이터베이스가 그 서버에 있으면 127.0.0.1입니다.",
  "conn.ssh.host": "SSH 호스트",
  "conn.ssh.user": "SSH 사용자",
  "conn.ssh.auth": "로그인",
  "conn.ssh.authPassword": "비밀번호",
  "conn.ssh.authKey": "개인 키",
  "conn.ssh.password": "SSH 비밀번호",
  "conn.ssh.passphrase": "키 암호",
  "conn.ssh.secretKeep": "비워 두면 저장된 값을 유지합니다",
  "conn.ssh.secretUnset": "설정되지 않았습니다",
  "conn.ssh.passphraseOptional": "키가 암호로 보호된 경우에만",
  "conn.ssh.secretClear": "저장된 값 지우기",
  "conn.ssh.keyFile": "키 파일",
  "conn.ssh.keyNone": "고른 파일이 없습니다",
  "conn.ssh.choose": "고르기…",
  "conn.ssh.verify": "확인",
  "conn.ssh.hostKey": "호스트 키",
  "conn.ssh.hostKeyNone": "처음 접속할 때 물어봅니다",
  "conn.ssh.forget": "잊기",
  "conn.ssh.noTls":
    "터널이 SSH 서버까지의 구간을 이미 암호화하므로, 터널을 쓰는 동안 TLS와 SRV는 꺼집니다.",
  "conn.ssh.trustText":
    "SSH 서버 {host}이(가) 이 호스트 키를 보냈습니다. 신뢰할까요? 확실하지 않으면 서버의 키와 비교해 보세요.",
  "conn.ssh.trust": "신뢰",
  "conn.ssh.trustTitle": "{host}의 SSH 호스트 키를 신뢰할까요?",
  "conn.ssh.trustFailed": "SSH 호스트 키를 읽지 못했습니다",

  "conn.menu.title": "커넥션 가져오기/내보내기",
  "conn.menu.export": "커넥션 내보내기…",
  "conn.menu.import": "커넥션 가져오기…",
  "conn.export.busy": "커넥션을 내보내는 중…",
  "conn.export.failed": "내보내기에 실패했습니다",
  "conn.export.title": "커넥션 내보내기",
  "conn.export.passphraseHelp":
    "저장된 비밀번호(DB 비밀번호, SSH 비밀번호, 키 암호)가 이 암호로 암호화되어 파일에 들어갑니다. 비밀번호를 다시 가져올 때 이 암호가 필요하며, DBique는 암호를 복구할 수 없습니다.",
  "conn.export.passphrase": "내보내기 암호",
  "conn.export.confirm": "암호 확인",
  "conn.export.next": "파일 선택…",
  "conn.export.tooShort": "암호는 8자 이상이어야 합니다.",
  "conn.export.mismatch": "두 암호가 서로 다릅니다.",
  "conn.export.done":
    "커넥션 {connections}개와 폴더 {folders}개를 {path}에 내보냈습니다. 저장된 비밀번호는 입력한 암호로 암호화되어 들어 있습니다.",
  "conn.import.busy": "커넥션 파일을 읽는 중…",
  "conn.import.failed": "가져오기에 실패했습니다",
  "conn.import.title": "커넥션 가져오기",
  "conn.import.summary":
    "새로 {added}개, 이미 있어서 건너뜀 {skipped}개, 새 폴더 {folders}개.",
  "conn.import.passwords":
    "파일에는 비밀번호가 없습니다. 접속하기 전에 각 커넥션에서 입력하세요.",
  "conn.import.sealed":
    "파일에 저장된 비밀번호가 있습니다. 내보낼 때 입력한 암호로 암호화되어 있으니, 비밀번호도 가져오려면 그 암호를 입력하고, 비워 두면 비밀번호 없이 커넥션만 가져옵니다.",
  "conn.import.passphrase": "내보내기 암호",
  "conn.import.duplicate": "이미 있음",
  "conn.import.nothing": "새로 가져올 것이 없습니다.",
  "conn.import.confirm": "가져오기",
  "conn.import.done":
    "커넥션 {added}개를 가져왔습니다 (건너뜀 {skipped}개, 새 폴더 {folders}개). 접속하기 전에 비밀번호를 입력하세요.",
  "conn.import.doneSecrets":
    "커넥션 {added}개를 가져왔습니다 (건너뜀 {skipped}개, 새 폴더 {folders}개). {secrets}개는 저장된 비밀번호도 복원했습니다. 나머지는 접속하기 전에 비밀번호를 입력하세요.",
  "conn.import.rejected":
    "{rejected}개 커넥션은 파일 속 서버가 비밀번호를 저장했을 때의 서버와 달라서 비밀번호 없이 가져왔습니다. 파일이 수정됐을 수 있으니, 비밀번호를 입력하기 전에 그 커넥션을 확인하세요.",

  "conn.monitor.title": "{name}에서 Monitor를 열까요?",
  "conn.monitor.message":
    "MONITOR는 서버가 실행하는 모든 명령을 (민감한 값이 있을 수 있습니다) 그대로 보여 주고 서버를 느리게 합니다. 30초 또는 5,000줄이면 스스로 멈춥니다.",
  "conn.monitor.open": "Monitor 열기",
  "conn.monitor.refused":
    "{name}은(는) 운영 커넥션이라 MONITOR를 거부합니다: 서버가 실행하는 모든 명령을 보여 주고 서버를 느리게 하기 때문입니다. 다른 커넥션을 쓰거나, 이 커넥션 설정에서 Production을 끄세요.",
};
