// Settings > About.
export const en = {
  "about.title": "About",
  "about.tagline": "Desktop client for MySQL, MongoDB and Redis",
  "about.beta": "Beta",
  "about.updates": "Updates",
  "about.status": "Status",
  "about.upToDate": "Up to date",
  "about.notChecked": "Not checked yet",
  "about.checking": "Checking…",
  "about.ready": "DBique {version} is downloaded and ready to install",
  "about.check": "Check for updates",
  "about.restart": "Restart to update",
  "about.checkedAt":
    "Last checked {time}. DBique checks on start and every hour, and downloads a new version in the background.",
  "about.autoCheck":
    "DBique checks on start and every hour, and downloads a new version in the background.",
  "about.links": "Links",
  "about.releaseNotes": "Release notes",
  "about.reportBug": "Report a bug",
  "about.manual": "User manual",
  "about.support": "Troubleshooting",
  "about.dataDir": "Data folder",
  "about.openDataDir": "Open",
  "about.dataDirHint":
    "Connections, settings and query history. Passwords and API keys are in the OS keyring, not here.",
  "about.systemInfo": "System info",
  "about.copySystemInfo": "Copy",
  "about.systemInfoHint":
    "For a bug report: the versions of DBique, the OS, the WebView and the AI agent. No connections, commands or keys.",
  "about.license": "License",
} as const;

export const ko: Record<keyof typeof en, string> = {
  "about.title": "정보",
  "about.tagline": "MySQL, MongoDB, Redis 데스크톱 클라이언트",
  "about.beta": "베타",
  "about.updates": "업데이트",
  "about.status": "상태",
  "about.upToDate": "최신 버전입니다",
  "about.notChecked": "아직 확인하지 않았습니다",
  "about.checking": "확인하는 중…",
  "about.ready": "DBique {version}을(를) 내려받아 설치할 준비가 됐습니다",
  "about.check": "업데이트 확인",
  "about.restart": "다시 시작해서 업데이트",
  "about.checkedAt":
    "마지막 확인: {time}. DBique는 시작할 때와 1시간마다 업데이트를 확인하고, 새 버전은 백그라운드에서 내려받습니다.",
  "about.autoCheck":
    "DBique는 시작할 때와 1시간마다 업데이트를 확인하고, 새 버전은 백그라운드에서 내려받습니다.",
  "about.links": "링크",
  "about.releaseNotes": "릴리스 노트",
  "about.reportBug": "버그 제보",
  "about.manual": "사용 설명서",
  "about.support": "문제 해결",
  "about.dataDir": "데이터 폴더",
  "about.openDataDir": "열기",
  "about.dataDirHint":
    "커넥션, 설정, 쿼리 기록이 저장되는 곳입니다. 비밀번호와 API 키는 여기가 아니라 OS 키링에 저장됩니다.",
  "about.systemInfo": "시스템 정보",
  "about.copySystemInfo": "복사",
  "about.systemInfoHint":
    "버그를 제보할 때 쓰세요. DBique, OS, WebView, AI 에이전트의 버전만 담기며, 커넥션, 명령, 키는 들어가지 않습니다.",
  "about.license": "라이선스",
};
