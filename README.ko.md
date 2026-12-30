<p align="center">
  <img src="src-tauri/icons/128x128.png" width="96" alt="DBique 아이콘">
</p>

<h1 align="center">DBique</h1>

<p align="center">
  <em>An antique compass for modern databases.</em><br>
  <b>MySQL</b>, <b>MariaDB</b>, <b>PostgreSQL</b>, <b>SQLite</b>, <b>MongoDB</b>, <b>Redis</b>를 한 곳에서 다루는 가벼운 데스크톱 클라이언트입니다.<br>
  AI 어시스턴트가 쿼리를 써 주지만, 실행할지는 늘 사용자가 정합니다.
</p>

<p align="center">
  <a href="https://github.com/antiquelooper/DBique/releases"><img src="https://img.shields.io/github/v/release/antiquelooper/DBique?include_prereleases&label=release" alt="최신 릴리스"></a>
  <a href="https://github.com/antiquelooper/DBique/actions/workflows/ci.yml"><img src="https://github.com/antiquelooper/DBique/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-555" alt="Windows, macOS, Linux">
</p>

<p align="center"><a href="README.md">English</a> · <b>한국어</b></p>

![DBique: 커넥션 트리, MySQL 쿼리와 결과, Claude가 연결된 AI 패널](docs/images/screenshot.png)

> **베타 (0.5.11)** 버전입니다. 아직 활발히 개발 중이라 다듬어지지 않은 곳이 있을 수 있습니다. 불편한 점은 [이슈](https://github.com/antiquelooper/DBique/issues)로 알려 주세요.

## 설치

[Releases](https://github.com/antiquelooper/DBique/releases)에서 OS에 맞는 파일을 내려받으세요. 아직 코드 서명을 하지 않아서 처음 실행할 때 OS 경고가 한 번 뜹니다. 설치한 뒤에는 실행할 때와 1시간마다 새 버전을 확인해 알려 줍니다. 누를 때만 내려받고, 다시 시작하면 업데이트됩니다.

| OS                                   | 파일                        | 처음 실행할 때                                                                                                                                                                                                                                             |
| ------------------------------------ | --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Windows 10/11 (64비트)               | `…_x64-setup.exe`           | SmartScreen 경고가 뜨면 **추가 정보 › 실행**을 누르세요. Windows 10에서 창이 하얗게만 보이면 [WebView2 런타임](https://developer.microsoft.com/microsoft-edge/webview2/)을 설치하세요                                                                      |
| macOS 11 이상 (Apple Silicon, Intel) | `…_universal.dmg`           | 앱을 응용 프로그램 폴더로 옮긴 뒤 실행하세요. "확인되지 않은 개발자" 경고가 뜨면 **시스템 설정 › 개인정보 보호 및 보안** 맨 아래의 **그래도 열기**를 누르면 됩니다. 터미널에서 `xattr -dr com.apple.quarantine /Applications/DBique.app`을 실행해도 됩니다 |
| Linux (x86_64, glibc 2.35 이상)      | `.AppImage`, `.deb`, `.rpm` | AppImage는 `chmod +x DBique_*.AppImage`로 실행 권한을 준 뒤 실행하세요. 비밀번호를 저장하려면 GNOME Keyring이나 KWallet 같은 Secret Service가 실행 중이어야 합니다                                                                                         |

> macOS와 Linux 버전은 CI 빌드와 단위 테스트만 통과했고, 실제 기기에서는 아직 확인하지 못했습니다(실험 단계). 문제가 생기면 [이슈](https://github.com/antiquelooper/DBique/issues)로 알려 주세요.

## 주요 기능

- **커넥션**: 폴더 안에 폴더로 정리, SSH 터널, 직접 지정한 CA로 TLS 접속, 운영 DB 보호(쓰기 작업마다 확인), 암호화한 내보내기와 가져오기, 연결 상태 표시
- **MySQL, MariaDB**: 자동 완성되는 SQL 에디터, 페이지 단위로 넘기는 결과 표와 그 자리에서 고치기, 덤프와 복원, 스키마 비교와 동기화, 테이블 도구
- **PostgreSQL**: 같은 SQL 에디터, 페이지 단위로 넘기는 결과 표와 그 자리에서 고치기, 테이블 도구, 내보내기와 CSV 가져오기, 스키마 비교와 동기화, 덤프와 복원, 역할, LISTEN/NOTIFY, 확장
- **SQLite**: 데이터베이스 파일 열기와 새로 만들기, 같은 SQL 에디터, 페이지 단위로 넘기는 결과 표와 그 자리에서 고치기, 테이블 도구, 내보내기와 CSV 가져오기, 무결성 검사, vacuum과 백업
- **MongoDB**: `db.users.find({})` 형태의 문장 실행(JSON 명령 문서도 가능), 문서 보기, 스키마 보기, 내보내기와 가져오기
- **Redis**: CLI 콘솔, `:` 기준으로 묶어 보여 주는 키 트리(`KEYS` 없이 `SCAN`만 사용), 모든 타입의 키 편집 탭, 패턴으로 한꺼번에 처리하기
- **AI 어시스턴트**: 말로 설명하면 쿼리로 바꿔 줍니다. PC에 설치한 코딩 에이전트(Codex, Claude, Grok, OMP, 그 밖의 ACP 명령. API 키 필요 없음)나 OpenAI 호환 API(OpenAI, Ollama, LM Studio, OpenRouter)를 씁니다. 저절로 실행되는 것은 없습니다. 쿼리를 에디터에 넣거나, Run을 하나씩 승인해야 실행됩니다
- **비밀번호는 OS 자격 증명 저장소에만** 저장합니다(Windows 자격 증명 관리자, macOS 키체인, Secret Service). 평문 파일에는 절대 남기지 않습니다
- 쿼리 기록, 패널마다 다른 글꼴과 색, 라이트·다크 테마, 영어·한국어 화면, 앱 안 도움말

## 문서

- [사용 설명서](docs/manual/01-start.md) ([English](docs/manual/en/01-start.md)). 앱의 **도움말**에서도 볼 수 있습니다
- [기여 안내](CONTRIBUTING.md)(영어): 개발 환경 준비, 검사, 코드 규칙, 테스트 DB, 빌드와 릴리스

## 개발

Tauri 2로 만들었습니다. 백엔드는 Rust, 프론트엔드는 React + TypeScript입니다. Rust stable, Node.js LTS, pnpm이 필요합니다(OS별 준비물과 검사 명령은 [CONTRIBUTING.md](CONTRIBUTING.md)에 있습니다).

```sh
pnpm install
pnpm tauri dev
```

## 라이선스

다음 두 라이선스 중 원하는 것을 골라 쓸 수 있습니다.

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT 라이선스 ([LICENSE-MIT](LICENSE-MIT))

따로 밝히지 않는 한, DBique에 넣을 목적으로 보내 주신 기여(Apache-2.0 라이선스의 정의에 따름)는 추가 조건 없이 위와 같은 이중 라이선스로 제공됩니다.

DBique라는 이름과 로고는 이 라이선스에 포함되지 않습니다.
