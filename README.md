# rmonitor

A small, fast system monitor for the terminal, written in Rust.

It shows CPU, memory, swap, load average, disks, network throughput and the
busiest processes — as a one-off snapshot, as a live view, or as JSON for
scripts and dashboards.

```
 rmonitor · studio-mac                            q quit · r refresh · every 1s
 up 2d 19h · macOS 15.3 · arm64 · Apple M4 Pro · 14 cores
───────────────────────────────────────────────────────────────────────────
 CPU     ██████░░░░░░░░░░░░░░░░░░░░░░ 20.7%
 Memory  █████████████████████░░░░░░░ 14.4 GiB / 24 GiB · 60%
 Swap    █████████░░░░░░░░░░░░░░░░░░░ 669 MiB / 2 GiB
 Load     3.14  2.73  2.91
───────────────────────────────────────────────────────────────────────────
 PROCESSES (top 5 of 649)
     PID    CPU%       MEM  NAME
   85629    41.9   807 MiB  plugin-container
   90789    20.8    14 MiB  rmonitor
     769     6.8   111 MiB  Endpoint_Security_VPN
───────────────────────────────────────────────────────────────────────────
 DISKS
  /                   ████████████░░░░░░ 305 GiB / 460 GiB · 66%
───────────────────────────────────────────────────────────────────────────
 NETWORK
  en0     ↓ 12.2 KiB/s  ↑ 34.9 KiB/s
```

## Build and run

```sh
cargo build --release
./target/release/rmonitor
```

Or install it into `~/.cargo/bin`:

```sh
cargo install --path .
```

## Usage

```text
rmonitor [OPTIONS] [COMMAND]

Commands:
  snapshot  Print one snapshot and exit (default)
  watch     Redraw the snapshot continuously until `q` is pressed

Options:
  -i, --interval <DURATION>  Refresh interval for `watch` [default: 1s]
  -n, --top <N>              Number of processes to list [default: 5]
      --json                 Print one snapshot as JSON
      --no-color             Disable ANSI colors
  -h, --help
  -V, --version
```

Examples:

```sh
rmonitor                          # one snapshot
rmonitor watch                    # live view, refresh every second
rmonitor watch -i 250ms           # faster refresh
rmonitor watch -i 5s -n 10        # slower refresh, ten processes
rmonitor --json                   # machine-readable snapshot
rmonitor --json -n 20 | jq .cpu   # pipe into jq
rmonitor --no-color > stats.txt   # plain text for logs
```

Intervals accept `ms`, `s`, or a bare number of seconds: `100ms`, `1s`,
`2.5`, `1.5s`. The minimum is 100ms and the maximum is one hour.

### Watch mode

In an interactive terminal `watch` uses the alternate screen, hides the cursor
and redraws in place. Press `q` (or `Esc`, or `Ctrl-C`) to quit and `r` to
refresh immediately.

The layout fits the terminal: rows are taken from the least important section
first, so a frame never scrolls. On a short terminal you still get the metrics
and a few processes; on a tall one you also get all disks and interfaces.

When stdout is not a terminal (a pipe or a file), `watch` falls back to a plain
stream of snapshots separated by blank lines, which is convenient for logging.

### JSON output

`--json` prints a single snapshot with stable, snake_case keys:

```json
{
  "timestamp": 1796972649,
  "uptime_secs": 242438,
  "host": { "hostname": "...", "os": "...", "kernel": "...", "arch": "..." },
  "cpu": {
    "brand": "Apple M4 Pro",
    "logical_cores": 14,
    "physical_cores": 14,
    "usage_percent": 16.7,
    "per_core": [52.4, 47.6, 0.0]
  },
  "memory": { "total": 25769803776, "used": 15988391936, "available": 19165560832, "percent": 62.0 },
  "swap": { "total": 2147483648, "used": 701497344, "percent": 32.7 },
  "load": { "one": 4.05, "five": 2.95, "fifteen": 2.99 },
  "disks": [
    { "name": "Macintosh HD", "file_system": "apfs", "mount_point": "/", "total": 493921239040, "used": 327491256320, "available": 166429982720, "percent": 66.3 }
  ],
  "networks": [
    { "name": "en0", "rx_total": 11918534246, "tx_total": 791674880, "rx_per_sec": 12500.0, "tx_per_sec": 35700.0 }
  ],
  "processes": {
    "total": 649,
    "by_cpu": [{ "pid": 85629, "name": "plugin-container", "cpu_percent": 41.9, "memory": 846200832 }],
    "by_memory": [{ "pid": 769, "name": "Endpoint_Security_VPN", "cpu_percent": 6.8, "memory": 116391936 }]
  }
}
```

All sizes are in bytes and CPU percentages are `0..100` per core, so a process
using several cores can exceed 100.

## What gets monitored

- **CPU** — global and per-core usage (per-core values are in JSON).
- **Memory and swap** — used, total and available bytes.
- **Load average** — 1, 5 and 15 minute averages (where the OS provides them).
- **Disks** — real filesystems only; pseudo filesystems (`devfs`, `autofs`,
  `squashfs`, `proc`, `sysfs`, …) and macOS helper volumes
  (`/System/Volumes/*`, `/private/var/vm`) are hidden.
- **Network** — per-interface throughput. The first sample waits for the CPU
  priming interval, so it already reports a real rate. Loopback, idle
  interfaces and Apple peer-to-peer interfaces (`awdl*`, `llw*`) are hidden in
  the human output; JSON includes every interface with non-zero totals.
- **Processes** — top N by CPU and by memory. JSON contains both lists; the
  human output shows the CPU list with a memory column.

## How it works

The tool is built on [`sysinfo`](https://crates.io/crates/sysinfo) and does not
shell out to platform utilities. CPU usage is computed from deltas between
refreshes, so startup takes roughly 200ms (`MINIMUM_CPU_UPDATE_INTERVAL`) to
produce accurate numbers. Watch mode then takes one sample per interval.

Rendering is plain ANSI (no TUI framework), and colors are enabled only when
stdout is a terminal. The layout adapts to the terminal width and height:
values stay next to their bars, long names and mount points are truncated, and
sections shrink before the frame is allowed to scroll.

## Development

```sh
cargo test        # unit tests for formatting, rendering and CLI parsing,
                  # plus integration tests that run the real binary
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```
