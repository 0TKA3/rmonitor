# rmonitor

A small, fast system monitor for the terminal, written in Rust.

It shows CPU, memory, swap, load average, disks, network throughput and the
busiest processes — as a one-off snapshot, as a live interactive view with
search, sorting and process control, or as JSON for scripts and dashboards.

```
 rmonitor · studio-mac                                                   every 1s
 Overview  [Processes]  Disks  Network
 up 2d 19h · macOS 15.3 · arm64 · Apple M4 Pro · 14 cores
───────────────────────────────────────────────────────────────────────────
 PROCESSES  3/649 · CPU ↓
      PID     CPU%        MEM  NAME
   85629     41.9    807 MiB  plugin-container
   90789     20.8     14 MiB  rmonitor
     769      6.8    111 MiB  Endpoint_Security_VPN
     620      0.8    5.2 MiB  cfprefsd
───────────────────────────────────────────────────────────────────────────
 ↑↓: select · →: details · /: search · s: sort · p: pause · q: quit
```

## Install

### One-line install

```sh
curl -fsSL https://raw.githubusercontent.com/0TKA3/rmonitor/master/install.sh | sh
```

The script installs Rust with rustup if `cargo` is missing, builds rmonitor
from this repository and puts `rmonitor`, `rmon` and `rmoni` into
`~/.cargo/bin`. Environment variables adjust it:

```sh
# install a specific tag or commit
curl -fsSL https://raw.githubusercontent.com/0TKA3/rmonitor/master/install.sh | RMONITOR_REF=<tag-or-commit> sh

# install into another directory (binaries go to $RMONITOR_ROOT/bin)
curl -fsSL https://raw.githubusercontent.com/0TKA3/rmonitor/master/install.sh | RMONITOR_ROOT=/opt/rmonitor sh
```

Building from source takes a minute or two. Once installed, `rmonitor --version`
confirms the setup.

### From a checkout

`rmonitor`, `rmon`, and `rmoni` are three names for the same tool. Installing
the package creates all three binaries in Cargo's bin directory (`~/.cargo/bin`
by default):

```sh
cargo install --path .
```

Make sure `~/.cargo/bin` is on your `PATH` (rustup adds it automatically), then:

```sh
rmonitor --version
rmon --snapshot
rmoni --json | jq .cpu
```

To update an existing installation after changing the code:

```sh
cargo install --path . --force
```

To install only one of the names:

```sh
cargo install --path . --bin rmonitor
```

### Run without installing

```sh
cargo build --release
./target/release/rmonitor
./target/release/rmon --snapshot
./target/release/rmoni --json
```

## Usage

```text
rmonitor [OPTIONS]

Options:
  -i, --interval <DURATION>  Refresh interval in watch mode [default: 1s]
  -n, --top <N>              Number of processes shown in the overview and JSON [default: 5]
  -s, --snapshot             Print a single snapshot and exit instead of watching
      --json                 Print one snapshot as JSON (implies --snapshot)
      --no-color             Disable ANSI colors
      --ascii                Use plain ASCII instead of Unicode symbols
  -h, --help
  -V, --version
```

Colors follow the usual CLI conventions: `--no-color` wins, then `NO_COLOR`,
then `CLICOLOR_FORCE` / `CLICOLOR`, and finally the terminal. Output that is not
a terminal is plain text.

`rmonitor` starts the interactive view by default. Examples:

```sh
rmonitor                          # live view, refresh every second
rmonitor -i 250ms                 # faster refresh
rmonitor -i 5s -n 10              # slower refresh, ten processes
rmonitor --snapshot               # one snapshot and exit
rmonitor --snapshot --no-color    # plain text for logs
rmonitor --json                   # one machine-readable snapshot
rmonitor --json -n 20 | jq .cpu   # pipe into jq
```

Intervals accept `ms`, `s`, or a bare number of seconds: `200ms`, `1s`,
`2.5`, `1.5s`. The minimum is 200ms (the CPU sampling interval of the OS
layer; faster refreshes would only repeat the previous numbers) and the maximum
is one hour.

### Watch mode

Watch mode is the default and starts with a 1s refresh. It is an interactive
view with four tabs: **Overview**, **Processes**, **Disks** and **Network**.
The layout fits the terminal, so a frame never scrolls.

| Key | Action |
| --- | --- |
| `Tab` / `Shift+Tab` (or `1`…`4`) | Switch tab |
| `↑` / `↓` | Move the selection |
| `Shift+↑` / `Shift+↓` | Move ten rows at a time (hold the key to keep moving) |
| `PageUp` / `PageDown`, `Home` / `End` | Jump ten rows / to the first and last row |
| `→` or `Enter` | Open details for the selected process, disk or interface |
| `←` or `Esc` | Back to the list (or clear the process filter) |
| `/` | Search processes by name or PID (Processes tab) |
| `s` / `S` | Cycle sort key / reverse sort direction |
| `p` / `P` | Pause or resume automatic refreshes |
| `k` | Kill the selected process (Processes tab, from the list or its detail screen) |
| `y` / `K` / `n` | Confirm graceful stop / force kill / cancel the kill |
| `r` | Refresh immediately |
| `t` | Toggle the process tree (Processes tab, on by default) |
| `u` | Show only your own processes (Processes tab) |
| `?` | Show or hide the list of all keys |
| `q` / `Ctrl-C` | Quit |

Command keys work in any layout. Russian and Ukrainian letters act as the
QWERTY key in the same position (`з` is `p`, `н` is `y`), so `к` is `r` and
`Ctrl-С` quits. Search takes the characters exactly as typed.

The Overview tab is the compact dashboard. The other tabs show the full,
scrollable list: every visible process (not just `--top`), every real
filesystem, and every usable network interface. Selections stick to the same
process/disk/interface across refreshes, even when the list is re-sorted.

**Searching.** In the Processes tab press `/`, type a fragment of the process
name (or a PID) and press `Enter` to apply. The filter is live and
case-insensitive. `Esc` while typing restores the filter that was active before
`/`; `Esc` in the list clears it. The title shows the current match count and
the active filter.

**Sorting.** `s` cycles through CPU, memory, disk read, disk write, name and
PID; `S` reverses the direction. The sort applies to both the Overview's
top-process list and the Processes tab, and the current key is shown in the
title (`CPU ↓`, `memory ↓`, `name ↑`, …).

**Pausing.** `p` (or `P`) freezes the sample: the numbers and lists stop
changing and no background collection runs, so the monitor is idle while you
inspect it. Navigation, tab switching, sorting, search and detail screens keep
working on the frozen data; the title shows `PAUSED` and the footer offers
`p: resume`. `r` still takes a single fresh sample and leaves the view paused.

**Killing.** In the Processes tab, select a process and press `k`; there is no
need to open its detail first. Confirm with `y` (ask the process to stop
gracefully) or `K` (force kill). `n`/`Esc` cancels.
PID 1 is refused; permission errors are reported in the footer. Killing
rmonitor itself works too: the alternate screen and cursor are restored
*before* the signal is sent, so the monitor exits without leaving the terminal
broken. A successful kill closes the detail screen, refreshes the list
immediately and shows a status line.

Detail screens show extra data gathered on demand: process status, parent,
virtual memory, run time, executable, command line and disk I/O; disk kind,
flags and I/O totals; interface MAC, MTU, addresses, totals, packets and errors.

When stdout is not a terminal (a pipe or a file), watch mode falls back to a
plain stream of snapshots separated by blank lines, which is convenient for
logging. Use `--snapshot` if you want just one frame instead of a stream.

### Snapshot and JSON output

`--snapshot` prints a single snapshot and exits. `--json` implies
`--snapshot` and prints the same data with stable, snake_case keys:

```json
{
  "schema_version": 1,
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
    { "name": "Macintosh HD", "file_system": "apfs", "mount_point": "/", "kind": "SSD", "removable": false, "read_only": true, "total": 493921239040, "used": 327491256320, "available": 166429982720, "read_total": 270582939648, "written_total": 87241523200, "percent": 66.3 }
  ],
  "networks": [
    { "name": "en0", "mac": "aa:bb:cc:dd:ee:ff", "mtu": 1500, "addresses": ["192.168.1.5/24"], "rx_total": 11918534246, "tx_total": 791674880, "rx_per_sec": 12500.0, "tx_per_sec": 35700.0, "packets_rx": 9814118, "packets_tx": 2411725, "errors_rx": 0, "errors_tx": 0 }
  ],
  "processes": {
    "total": 649,
    "by_cpu": [{ "pid": 85629, "name": "plugin-container", "cpu_percent": 41.9, "memory": 846200832, "disk_read": 12582912, "disk_written": 3145728, "disk_read_per_sec": 0.0, "disk_written_per_sec": 4096.0, "parent": 1, "user": "alfa" }],
    "by_memory": [{ "pid": 769, "name": "Endpoint_Security_VPN", "cpu_percent": 6.8, "memory": 116391936, "disk_read": 0, "disk_written": 0, "disk_read_per_sec": 0.0, "disk_written_per_sec": 0.0, "parent": 1, "user": "root" }]
  }
}
```

All sizes are in bytes and CPU percentages are `0..100` per core, so a process
using several cores can exceed 100. `schema_version` changes only when a field
is renamed or removed; new fields are added without a bump.

## What gets monitored

- **CPU** — global and per-core usage (per-core values are in JSON). The
  Overview adds a sparkline of the last ten CPU and memory samples.
- **Memory and swap** — used, total and available bytes.
- **Load average** — 1, 5 and 15 minute averages (where the OS provides them).
- **Disks** — real filesystems only; pseudo filesystems (`devfs`, `autofs`,
  `squashfs`, `proc`, `sysfs`, …) and macOS helper volumes
  (`/System/Volumes/*`, `/private/var/vm`) are hidden.  The Disks tab shows
  device name, kind, flags and read/write totals; the overview stays compact.
- **Network** — per-interface throughput, addresses, packets and errors. The
  first sample waits for the CPU priming interval, so it already reports a real
  rate. The Overview hides loopback, idle interfaces and Apple peer-to-peer
  interfaces (`awdl*`, `llw*`); the Network tab lists every usable interface,
  and JSON includes every interface with non-zero totals.
- **Processes** — the Overview shows the top N by the selected sort key; the
  Processes tab keeps the full list with live search, sorting and selection.
  JSON contains the top N by CPU and by memory, including disk I/O totals.
  Detail screens are available on the Processes, Disks and Network tabs. The
  Processes tab also shows per-process disk read and write rates (`READ/s`,
  `WRITE/s`), which are sorted by rate.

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
