<p align="center">
  <img src="src-tauri/icons/128x128.png" width="96" alt="DBique 아이콘">
</p>

<h1 align="center">DBique</h1>

<p align="center">
  <em>An antique compass for modern databases.</em><br>
  <b>MySQL</b>, <b>MongoDB</b>, <b>Redis</b>를 다루는 가벼운 데스크톱 클라이언트. AI 어시스턴트는 아무것도 저절로 실행하지 않는다.
</p>

<p align="center">
  <a href="https://github.com/antiquelooper/DBique/releases"><img src="https://img.shields.io/github/v/release/antiquelooper/DBique?include_prereleases&label=release" alt="최신 릴리스"></a>
  <a href="https://github.com/antiquelooper/DBique/actions/workflows/ci.yml"><img src="https://github.com/antiquelooper/DBique/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-555" alt="Windows, macOS, Linux">
</p>

<p align="center"><a href="README.md">English</a> · <b>한국어</b></p>

![DBique: 커넥션 트리, MySQL 쿼리와 결과, Claude가 연결된 AI 패널](docs/images/screenshot.png)

> **상태: pre-alpha (0.2.0).** 개발 중. 커넥션을 폴더로 정리하고, 쿼리를 실행하고, 데이터를 보고 고치며, AI 어시스턴트가 쓴 쿼리를 직접 확인해 실행할 수 있다.

## 설치

[Releases](https://github.com/antiquelooper/DBique/releases)에서 OS에 맞는 파일을 받는다. 설치 파일은 아직 코드 서명을 하지 않아서, 처음 한 번은 OS가 경고한다.

| OS                                   | 파일                          | 처음 열 때                                                                                                                                                                                                                           |
| ------------------------------------ | ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Windows 10/11 (64비트)               | `…_x64-setup.exe` 또는 `.msi` | SmartScreen이 막으면 **추가 정보 › 실행**. Windows 10에서 빈 창이 뜨면 [WebView2 런타임](https://developer.microsoft.com/microsoft-edge/webview2/)을 설치한다                                                                        |
| macOS 11 이상 (Apple Silicon, Intel) | `…_universal.dmg`             | 앱을 응용 프로그램 폴더로 옮긴 뒤 열면 "확인되지 않은 개발자" 경고가 뜬다. **시스템 설정 › 개인정보 보호 및 보안**의 맨 아래에서 **그래도 열기**를 누른다. 또는 터미널에서 `xattr -dr com.apple.quarantine /Applications/DBique.app` |
| Linux (x86_64, glibc 2.35 이상)      | `.AppImage`, `.deb`, `.rpm`   | AppImage는 `chmod +x DBique_*.AppImage` 뒤 실행. 비밀번호를 저장하려면 GNOME Keyring이나 KWallet 같은 Secret Service가 떠 있어야 한다                                                                                                |

> macOS와 Linux 판은 CI에서 빌드와 단위 테스트만 거쳤고 실제 기기에서는 아직 써 보지 않았다(실험적). 문제가 있으면 이슈로 알려 주길 바란다.

## 기능

- **커넥션**: 중첩 폴더, SSH 터널, 운영 보호(쓰기 전에 확인), 암호화한 내보내기/가져오기, 연결 상태 표시
- **MySQL**: 자동 완성 SQL 에디터, 페이지 단위 결과 그리드와 결과에서 바로 고치기, 덤프와 복원, 스키마 비교와 동기화, 테이블 도구
- **MongoDB**: `db.users.find({})` 같은 문장(JSON 명령 문서도 가능), 문서 보기, 스키마 보기, 내보내기/가져오기
- **Redis**: CLI 콘솔, `:`로 묶은 키 트리(`KEYS` 대신 `SCAN`), 타입별 키 탭, 패턴 단위 일괄 작업
- **AI 어시스턴트**: 자연어를 쿼리로 바꾼다. 로컬 코딩 에이전트(Codex, Claude, Grok, OMP, 직접 입력한 ACP 명령, API 키 불필요)나 OpenAI 호환 API(OpenAI, Ollama, LM Studio, OpenRouter)를 쓴다. 저절로 실행되는 것은 없고, 에디터에 넣거나 Run을 하나씩 승인해야 실행된다
- **비밀정보는 OS 자격 증명 저장소에만** (Windows 자격 증명 관리자, macOS 키체인, Secret Service). 평문 파일에는 남기지 않는다
- 쿼리 기록, 패널별 글꼴과 색, 라이트/다크 테마, 영어·한국어 화면, 앱 안 도움말

## 문서

- [사용 설명서](docs/manual/01-start.md) ([English](docs/manual/en/01-start.md)), 앱의 **도움말**에서도 볼 수 있다
- [기여 안내](CONTRIBUTING.md) (영어): 준비, 검사, 코드 규칙, 테스트 DB, 빌드와 릴리스

## 개발

Rust stable, Node.js LTS, pnpm이 필요하다(OS별 준비물과 검사 명령은 [CONTRIBUTING.md](CONTRIBUTING.md)).

```sh
pnpm install
pnpm tauri dev
```

## 라이선스

다음 중 하나를 골라 쓸 수 있다.

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT 라이선스 ([LICENSE-MIT](LICENSE-MIT))

따로 밝히지 않는 한, DBique에 포함되도록 의도적으로 제출한 기여(Apache-2.0 라이선스의 정의에 따름)는 추가 조건 없이 위와 같은 이중 라이선스로 제공된다.

DBique 이름과 로고는 이 라이선스에 포함되지 않는다.
