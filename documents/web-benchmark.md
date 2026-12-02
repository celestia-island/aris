# Web rendering benchmark

Two pieces: a single-page renderer (`web_benchmark`) and a suite that drives it
over several pages (`scripts/web_bench_suite.py`).

## Build

```bash
cargo build -p aris-render --features "net js" --bin web_benchmark
```

`net` pulls in a blocking HTTP client for fetching pages and their subresources;
drop it to render only local files and `data:` URIs.

## One page

```bash
web_benchmark https://example.com out.png 1280 800
```

It fetches (or reads) the page, renders it through the same Blitz + Vello CPU
pipeline the browser uses, and writes a PNG — no window, no display, no input.
One line goes to stdout:

```
BENCHMARK target=... html_bytes=... frame=1280x800 load_ms=... render_ms=... write_ms=... total_ms=... out=...
```

so a slow page can be attributed to fetching, rendering or encoding.

## The suite

```bash
scripts/web_bench_suite.py                                 # default sites + fixtures, 3 samples
scripts/web_bench_suite.py --samples 5                     # medians over more samples
scripts/web_bench_suite.py --only-offline                  # no network
scripts/web_bench_suite.py --baseline-dir bench/baseline   # compare frames
scripts/web_bench_suite.py --update-baseline --baseline-dir bench/baseline
```

It prints a per-page table of medians and can compare each frame against a saved
baseline, reporting the percentage of differing pixels. Exit codes: `0` all
good, `1` a page failed to render, `2` bad arguments, `3` a frame drifted past
`--tolerance` (default 0.5%). `--json` writes the same data for tooling.

Two environment variables help on a shared box: `ARIS_WEB_BENCHMARK` (path to the
binary) and `CARGO_TARGET_DIR` (where to look for it).

## What the numbers mean

The suite reports wall-clock per stage on the machine it runs on. It is a
regression detector, not a spec: treat a jump against a saved baseline as the
signal, not the absolute milliseconds.
