# SDL fixture app

A deterministic SDL app for testing VRT as a black box. The same source builds against SDL2 or SDL3, linked dynamically or statically. The scene and the options (`--bug`, `--blink`, `--udp PORT`, `--preset-text`, `--log`, `--crash-after`, ...) are described in the comment at the top of `vrt_fixture.c`.

## Windows (Visual Studio or MinGW, SDL downloaded automatically)

```powershell
cmake -S . -B build-win-sdl2 -DVRT_FETCH_SDL=ON
cmake --build build-win-sdl2 --config Release
cmake -S . -B build-win-sdl3 -DVRT_FETCH_SDL=ON -DVRT_SDL3=ON
cmake --build build-win-sdl3 --config Release
# static linking: -DVRT_SDL_STATIC=ON
```

With MSYS2 MinGW-w64 (add `C:\msys64\mingw64\bin` to PATH):

```powershell
cmake -S . -B build-win-sdl2 -G Ninja -DCMAKE_BUILD_TYPE=Release -DVRT_FETCH_SDL=ON
cmake --build build-win-sdl2
```

The Visual Studio generator puts the exe in `build-win-sdl2\Release\`; adjust the paths in `examples/sdl-fixture/vrt.yaml` in that case.

## Cross-building the Windows exe on Linux

```bash
cmake -S . -B build-win-sdl2 -DCMAKE_TOOLCHAIN_FILE=mingw-w64.cmake -DCMAKE_BUILD_TYPE=Release -DVRT_FETCH_SDL=ON
cmake --build build-win-sdl2 -j
```

## Linux (installed SDL2)

```bash
sudo apt install libsdl2-dev
cmake -S . -B build-linux -DCMAKE_BUILD_TYPE=Release && cmake --build build-linux
```
