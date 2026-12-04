# 프로젝트와 케이스 형식

## vrt.yaml

```yaml
name: my-app

# 베이스라인을 나누는 환경 키. 변수: {os} {os_version} {screen} {dpi} {scale} {host}
env_key: "{os}-{screen}-{scale}"

defaults:
  threshold:                  # 판정 기준 (프로젝트 → 스위트 → 체크포인트 순으로 덮어씀)
    max_diff_ratio: 0.001     # 다른 픽셀 비율 상한 (기본 0.1 %)
    pixel_tolerance: 0.1      # 픽셀 하나의 색 차이 허용치 0..1 (YIQ, pixelmatch 와 같은 척도)
    ignore_antialiasing: true # 안티앨리어싱으로 보이는 픽셀은 차이로 세지 않음
    max_diff_pixels: 500      # (선택) 다른 픽셀 수 상한
    max_cluster_pixels: 100   # (선택) 가장 큰 차이 덩어리 크기 상한
    min_ssim: 0.98            # algorithm: ssim 일 때 하한
  stabilize:                  # 캡처 전 화면 안정 대기
    interval_ms: 100
    stable_frames: 3          # 연속으로 같아야 하는 프레임 수
    timeout_ms: 10000
    max_diff_ratio: 0.0       # 이 비율 이하로 바뀌면 "같은 프레임"으로 봄
  script_timeout_ms: 30000

targets:
  game:
    adapter: windows          # vrt-adapter-windows
    path: C:/games/mygame/game.exe   # 상대 경로는 프로젝트 폴더 기준
    args: [--windowed]
    cwd: C:/games/mygame      # 생략하면 exe 폴더
    env: { SDL_RENDER_DRIVER: software }
    window: { width: 1280, height: 720, x: 0, y: 0 }   # 클라이언트 영역 크기 고정
    window_title: "My Game"   # (선택) 제목으로 창 찾기. path 없이 쓰면 이미 떠 있는 창에 붙음
    startup_timeout_ms: 15000
    options:
      capture: auto           # auto(WGC, 실패 시 화면) | wgc | printwindow | screen
      input_delay_ms: 30      # 입력 후 대기
    on:                       # 호스트 OS 별 덮어쓰기
      linux: { adapter: x11, path: ./build/game }

suites:
  nightly:
    tags: [nightly]           # 태그가 하나라도 맞으면 포함
    cases: [login]            # 또는 id 로 직접
    threshold: { max_diff_ratio: 0.002 }
```

## 케이스 (cases/**/*.yaml)

```yaml
id: main-menu                 # 영문, 숫자, - _ . 만
title: 메인 메뉴
tags: [smoke, nightly]
target: game
vars: { user: qa }            # ${user} 로 사용
steps:
  - launch: {}
  - wait_stable: { masks: [{x: 1200, y: 0, w: 80, h: 20}] }
  - click: { x: 640, y: 360 }                    # 클라이언트 영역 좌표 (물리 픽셀)
  - click: { x: 10, y: 10, button: right, double: true }
  - mouse_move: { x: 100, y: 100 }
  - drag: { from: [10, 10], to: [200, 10] }
  - scroll: { x: 300, y: 300, dy: -3 }           # 휠 칸 수, + 위
  - key: { key: ctrl+s }                         # enter, esc, f5, left, alt+f4, shift+plus ...
  - key: { key: n, repeat: 3 }
  - type: { text: "hello ${user}" }              # 유니코드 텍스트
  - wait: { ms: 500 }
  - capture:
      name: menu                                 # 베이스라인 파일 이름
      region: { x: 0, y: 0, w: 640, h: 360 }     # (선택) 이 영역만 비교
      masks: [{ x: 1200, y: 0, w: 80, h: 20 }]   # 비교에서 제외 (시계, 커서)
      algorithm: pixel                           # pixel | ssim
      threshold: { max_diff_ratio: 0.0 }
      stable: true                               # 기본 true: 안정화 후 캡처
  - script: { run: [python, scripts/send.py, "${run_id}"], timeout_ms: 10000 }
  - script: { run: [scripts/replay.exe], background: true }   # 케이스가 끝나면 종료
  - packet: { proto: udp, to: "127.0.0.1:9000", hex: "01 02 ${code}" }
  - packet: { proto: tcp, to: "127.0.0.1:9001", text: "LOGIN qa", repeat: 3, interval_ms: 100 }
  - close: {}
```

### 스크립트 단계

- 상대 경로 프로그램(`scripts/x.py`)은 프로젝트 폴더 기준, 이름만 쓰면 PATH 에서 찾습니다.
- 환경 변수로 `VRT_RUN_ID`, `VRT_CASE_ID`, `VRT_PID`, `VRT_WINDOW`, `VRT_ARTIFACT_DIR`, `VRT_PROJECT_DIR` 와 케이스 변수 전체(`VRT_<이름>`)를 넘깁니다.
- 종료 코드가 0 이 아니거나 시간을 넘기면 케이스는 실행 오류(error)입니다.
- 표준 출력의 마지막 줄이 JSON 객체면 그 문자열/숫자 필드가 다음 단계의 `${변수}` 가 됩니다.
- 출력은 `.vrt/runs/<run>/<case>/script-N.log` 에 남습니다.

### 판정

| 결과 | 뜻 |
|---|---|
| pass | 기준 이내 |
| fail | 기준 초과, 또는 크기가 다름 |
| new | 이 환경 키의 베이스라인이 없음 → `vrt approve` |
| error | 실행 실패 (앱, 어댑터, 스크립트, 화면 잠금) |
