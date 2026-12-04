#!/usr/bin/env bash
# Black-box end-to-end check on Linux with a real SDL2 binary under Xvfb:
# NEW -> approve -> PASS -> regression (--bug) -> FAIL.
# Needs: libsdl2-dev cmake xvfb
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cargo build --manifest-path "$root/Cargo.toml"
cmake -S "$root/fixtures/sdl" -B "$root/fixtures/sdl/build-linux" -DCMAKE_BUILD_TYPE=Release >/dev/null
cmake --build "$root/fixtures/sdl/build-linux" >/dev/null
export PATH="$root/target/debug:$PATH"
if [ -z "${DISPLAY:-}" ]; then
  Xvfb :97 -screen 0 1280x800x24 >/dev/null 2>&1 &
  xvfb=$!
  trap 'kill $xvfb' EXIT
  export DISPLAY=:97
  sleep 1
fi
work=$(mktemp -d)
cp -r "$root/examples/sdl-fixture/." "$work/"
find "$work" -name baselines -prune -exec rm -r {} +
find "$work" -name .vrt -prune -exec rm -r {} +
sed -i "s|\.\./\.\./fixtures|$root/fixtures|" "$work/vrt.yaml"
cd "$work"
vrt run >/dev/null && { echo "expected NEW"; exit 1; } || true
vrt approve >/dev/null
vrt run >/dev/null || { echo "expected PASS"; exit 1; }
sed -i 's/--blink\]/--blink, --bug]/' vrt.yaml
if vrt run main-screen >/dev/null; then echo "regression not detected"; exit 1; fi
echo "linux e2e ok ($work)"
