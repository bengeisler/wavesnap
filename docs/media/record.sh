#!/usr/bin/env bash
# Makes the GIFs and pictures in this folder again: in a copy of the project, where the brake of the servo example opens too early
# and its motor lets go too early. Needs agg (https://github.com/asciinema/agg), Chromium, and Python with Pillow.
set -euo pipefail

media=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$media/../.." && pwd)
copy=$(mktemp -d)
trap 'rm -rf "$copy"' EXIT
target=${CARGO_TARGET_DIR:-$root/target}

(cd "$root" && cargo build --quiet --package cargo-wavesnap && cargo doc --quiet --package servo --no-deps)
export PATH=$target/debug:$PATH
git -C "$root" ls-files -z | (cd "$root" && tar c --null --files-from -) | tar x -C "$copy"
cd "$copy"
sed -i 's/brake_opens_after: 40,/brake_opens_after: 0,/; s/torque_off_after: 40,/torque_off_after: 10,/' examples/servo/src/lib.rs
# Not in the target directory of the project: cargo would take the changed drive for the one there.
CI= CARGO_TARGET_DIR=$copy/target cargo test --quiet --package servo -- --exact power_on stopping >"$copy/log" 2>&1 || true
[ "$(ls examples/servo/tests/snapshots/*.wave.new | wc -l)" = 2 ] || { cat "$copy/log"; exit 1; }

cargo wavesnap report --output "$copy/report.html"
python3 "$media/browser.py" "file://$copy/report.html" "$media/report.gif" \
  wait=1 move=790,250 wait=1 move=825,440 wait=1.5 key=f wait=1 key=f wait=1 key=s wait=0.5 \
  drag=765,440,870,440 wait=1.5 key=0 wait=0.5 key=2 wait=2 key=1 wait=1.5

HEIGHT=780 python3 "$media/browser.py" "file://$target/doc/servo/struct.Drive.html" "$media/rustdoc.png" wait=1

python3 "$media/terminal.py" "$copy" "$copy/review.cast" \
  "slow=cargo wavesnap review" Enter wait=1.5 n wait=1.5 + + wait=1.5 0 wait=1 j wait=2.5 r wait=1 r wait=1
colors=c62f30,0b7a1e,8a5a00,2370cd,8250df,1b7c83
agg --quiet --font-size 14 --fps-cap 10 --last-frame-duration 3 ${FONT_DIR:+--font-dir "$FONT_DIR"} \
  --font-family "${FONTS:-DejaVu Sans Mono,DejaVu Sans}" \
  --theme "ffffff,1f2328,1f2328,$colors,6e7781,6e7781,$colors,1f2328" "$copy/review.cast" "$media/review.gif"
ls -l "$media"/*.{gif,png}
