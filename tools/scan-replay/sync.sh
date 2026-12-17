#!/bin/sh
# Copy the app's planet scan into the rig (Tauri's command attribute and the SeAT calls taken
# out), then build:  ./sync.sh && cargo build --offline --release
here=$(cd "$(dirname "$0")" && pwd)
S="$here/../../src-tauri/src/planetscan"
D="$here/src/planetscan"
rm -rf "$here/src"; mkdir -p "$D"
cp "$here/main/main.rs" "$here/main/stubs.rs" "$here/src/"
for f in base catalog geom rings scan sky; do cp "$S/$f.rs" "$D/"; done
grep -v '^#\[tauri::command\]' "$S/mod.rs" > "$D/mod.rs"
cp "$here/seat_stub.rs" "$D/seat.rs"
cat "$here/replay.rs" >> "$D/mod.rs"
python3 - "$D/mod.rs" <<'PY'
import sys
p=sys.argv[1]; s=open(p).read()
old="                                self.fast_turn = true;\n                                pose.before = Some(now);"
if old in s:
    s=s.replace(old,"                                replay::COASTED.store(true, Ordering::Relaxed);\n"+old,1)
open(p,'w').write(s)
PY
