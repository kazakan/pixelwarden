#!/usr/bin/env bash
# Builds the four Windows SDL fixture variants (SDL2/SDL3, shared/static) with
# MinGW-w64 in an MSYS2 shell, into fixtures/sdl/build-win-*. SDL is fetched
# from GitHub. Used by the CI and release workflows.
set -euo pipefail
cd "$(dirname "$0")/../fixtures/sdl"
build() {
  cmake -S . -B "$1" -G Ninja -DCMAKE_BUILD_TYPE=Release -DVRT_FETCH_SDL=ON "${@:2}"
  cmake --build "$1"
}
build build-win-sdl2
build build-win-sdl2-static -DVRT_SDL_STATIC=ON
build build-win-sdl3 -DVRT_SDL3=ON
build build-win-sdl3-static -DVRT_SDL3=ON -DVRT_SDL_STATIC=ON
