# SDL 픽스처 앱

VRT 를 블랙박스로 시험하기 위한 결정적인 SDL 앱입니다. 같은 소스로 SDL2/SDL3, 동적/정적 링크를 모두 만들 수 있습니다. 화면 구성과 옵션(`--bug`, `--blink`, `--udp PORT`)은 `vrt_fixture.c` 맨 위 주석에 있습니다.

## Windows (Visual Studio 또는 mingw, SDL 자동 다운로드)

```powershell
cmake -S . -B build-win-sdl2 -DVRT_FETCH_SDL=ON
cmake --build build-win-sdl2 --config Release
cmake -S . -B build-win-sdl3 -DVRT_FETCH_SDL=ON -DVRT_SDL3=ON
cmake --build build-win-sdl3 --config Release
# 정적 링크: -DVRT_SDL_STATIC=ON
```

Visual Studio 생성기는 exe 를 `build-win-sdl2\Release\` 에 만듭니다. 그 경우 `examples/sdl-fixture/vrt.yaml` 의 경로를 맞춰 주세요.

## Linux 에서 Windows exe 크로스 빌드

```bash
cmake -S . -B build-win-sdl2 -DCMAKE_TOOLCHAIN_FILE=mingw-w64.cmake -DCMAKE_BUILD_TYPE=Release -DVRT_FETCH_SDL=ON
cmake --build build-win-sdl2 -j
```

## Linux (설치된 SDL2 사용)

```bash
sudo apt install libsdl2-dev
cmake -S . -B build-linux -DCMAKE_BUILD_TYPE=Release && cmake --build build-linux
```
