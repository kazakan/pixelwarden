# VRT — 범용 Visual Regression Test 시스템

코드를 고칠 수 없는 프로그램(컴파일된 SDL2/SDL3 바이너리 등)까지 **블랙박스로** 화면을 찍고, 입력을 넣고, 베이스라인과 비교하는 도구입니다. 지금은 v0.1(첫 버전)로, Rust 코어와 CLI, Windows 어댑터, Linux(X11) 어댑터가 들어 있습니다. GUI(Tauri)는 다음 단계입니다.

## 구성

```
crates/
  vrt-core/             코어 라이브러리: 케이스 모델(YAML), 비교 엔진, 안정화 대기,
                        어댑터 프로토콜(JSON-RPC over stdio), 저장소 인터페이스, 실행기, 리포트
  vrt-cli/              `vrt` 명령
  vrt-adapter-windows/  Windows 데스크톱/SDL 블랙박스: Windows.Graphics.Capture + SendInput
  vrt-adapter-x11/      Linux X11(Xvfb 포함) 블랙박스: Composite 캡처 + XTEST 입력 (Windows 와 같은 1급 대상)
  vrt-adapter-mock/     가짜 대상 앱 (전체 흐름 테스트용)
fixtures/sdl/           테스트용 SDL 앱 (SDL2/SDL3, 동적/정적 링크)
examples/sdl-fixture/   픽스처 앱을 대상으로 한 예제 프로젝트
docs/case-format.md     vrt.yaml과 케이스 YAML 형식
```

어댑터는 별도 프로세스(`vrt-adapter-<이름>`)로 실행되고 표준 입출력 JSON-RPC로 코어와 통신합니다. 대상 앱이나 어댑터가 죽어도 코어는 살아남고, 웹 어댑터(TypeScript + Playwright)처럼 다른 언어로도 어댑터를 만들 수 있습니다.

## 빠른 시작 (Windows)

```powershell
cargo build --release
# target\release\vrt.exe 와 vrt-adapter-windows.exe 가 같은 폴더에 있어야 합니다.
vrt init my-tests
cd my-tests
# vrt.yaml 의 targets.app.path 를 테스트할 exe 로 바꾸고 cases\example.yaml 을 고칩니다.
vrt doctor          # 어댑터, 대상 exe(SDL 링크 방식), 화면 잠금, 해상도/DPI 점검
vrt run             # 처음에는 모든 체크포인트가 NEW (베이스라인 없음)
vrt approve         # 실제 이미지를 베이스라인으로 승인 → baselines/ 를 git 커밋
vrt run             # 이제 비교: PASS / FAIL
vrt approve --failed  # 의도한 변경이면 실패한 체크포인트도 승인
```

종료 코드: `0` 모두 통과, `1` 시각 차이(FAIL 또는 NEW), `2` 실행 오류(앱 실행 실패, 스크립트 실패, 화면 잠금 등).

## 명령

| 명령 | 하는 일 |
|---|---|
| `vrt init [dir]` | 프로젝트 뼈대 생성 (`vrt.yaml`, `cases/`, `scripts/`, `.gitignore`, Git LFS 설정) |
| `vrt validate` | 실행 없이 모든 케이스 YAML 검사 |
| `vrt list [--tag t]` / `vrt list --runs` | 케이스 목록 / 실행 이력 |
| `vrt run [case...] [--tag t] [--suite s] [--fail-fast] [--new-ok] [--json]` | 실행하고 비교, `report.html`·`junit.xml` 생성 |
| `vrt approve [--run id] [--case c] [--checkpoint n] [--failed]` | 실제 이미지를 베이스라인으로 승인 |
| `vrt report [--run id]` | 리포트 다시 생성 |
| `vrt doctor` | 환경 점검 |
| `vrt inspect app.exe` | exe 의 아키텍처, import DLL, SDL2/SDL3 동적·정적 링크 판별 |
| `vrt compare a.png b.png [--mask x,y,w,h] [--out diff.png]` | PNG 두 장 직접 비교 |
| `vrt schedule --time 22:00 [--run-args "--suite nightly"]` | Windows 작업 스케줄러에 야간 실행 등록 (`--remove`, `--dry-run`) |

## 결과물 위치

```
baselines/<case>/<env>/<checkpoint>.png + .json   (git 으로 관리, 승인자·시각·해시 포함)
.vrt/runs/<run-id>/result.json, report.html, junit.xml, <case>/*.actual|expected|diff.png
```

`<env>` 는 환경 키(기본 `{os}-{screen}-{scale}`, 예: `windows-1920x1080-150pct`)로, 해상도나 DPI 배율이 다르면 다른 베이스라인과 비교합니다.

## 검증 상태 (v0.1)

| 부분 | 상태 |
|---|---|
| 코어, CLI, 비교 엔진, 저장소, 리포트, 스크립트/패킷 단계 | Linux 에서 단위·통합 테스트 통과 |
| 블랙박스 전체 흐름 (실행 → 안정화 → 캡처 → 비교 → 승인 → 회귀 감지) | Linux + Xvfb 에서 **실제 SDL2/SDL3 바이너리**(픽스처)로 확인 |
| TC 문서 P0 42개 | Linux 통합 테스트로 자동화, 모두 통과. TC별 상태와 Windows 전용 항목은 [docs/tc-status.md](docs/tc-status.md) |
| Windows 어댑터 (WGC 캡처, PrintWindow/화면 폴백, SendInput, 창 크기 고정, 화면 잠금 감지) | Windows 용 exe 크로스 빌드 성공. **실제 Windows 에서는 아직 실행해 보지 않음** |
| `vrt schedule` (schtasks 등록) | 명령 생성만 테스트. Windows 에서 실행 확인 필요 |
| SDL 링크 판별 (`vrt inspect`) | mingw 로 빌드한 SDL2/SDL3 동적·정적 exe 로 확인 |

Windows 에서 처음 확인할 것: `vrt doctor` → `examples/sdl-fixture` 에서 `vrt run` 두 번(NEW → approve → PASS).

## 빌드

```bash
cargo build --release            # 현재 OS
cargo test                       # 단위 + 통합 테스트 (mock 어댑터) + Linux 에서는 P0 TC 통합 테스트
cargo test --test linux_tc       # P0 TC 만 (Xvfb, cmake, SDL2 개발 패키지 필요)
# Linux 에서 Windows exe 만들기
rustup target add x86_64-pc-windows-gnu && sudo apt install mingw-w64
cargo build --release --target x86_64-pc-windows-gnu
```

## 다음 단계

- GUI (Tauri): 케이스 편집, 녹화기, 마스크 그리기, 결과 리뷰와 일괄 승인
- SDL 고급 모드: 동적 링크 대상에 프록시 DLL 로 Present 직후 캡처, 가상 시계
- UI Automation / 이미지 템플릿 기반 요소 지정
- 웹 어댑터 (TypeScript + Playwright), Android (adb)
- SQLite 인덱스, 서버 저장소 구현
