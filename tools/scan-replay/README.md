# Planet scan replay rig

Replays a planet-scan recording (`scan2-*-NNN.bin` from the app's Scans folder) through the app's
own planet scan code, off the PC, to see where the facing is lost and test a change before it ships.

    ./sync.sh && cargo build --offline --release
    python3 py/feed.py 'Scans/scan2-1797522315-00*.bin' > frames.raw
    target/release/pshar <planetscan folder copy> clicks.json < frames.raw > out.jsonl
    python3 py/cmp.py out.jsonl     # (paths inside point at the VIII recording)

`clicks.json`: client, planet {id, name, type}, go_ms (Start), list {x, y0, y5}, scan_ms, resource,
row, pace (1 = as recorded). The planetscan folder copy needs the planet's sky, base, rings and the
client's windows file. Env: FIND_TEST=1 (whole-sky find on placed pictures against the facing),
RECORD_TEST=1 (the recorder).
