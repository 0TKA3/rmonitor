use std::fmt::Write as _;

use crate::collect::{DiskInfo, NetworkInfo, Snapshot};
use crate::format;

const LABEL_W: usize = 8;
const METRIC_BAR_MAX: usize = 28;
const DISK_BAR_MAX: usize = 18;
const MAX_DISKS: usize = 5;
const MAX_NETWORKS: usize = 4;
const PID_W: usize = 6;
const CPU_W: usize = 6;
const MEM_W: usize = 8;

const CYAN: &str = "36";
const YELLOW: &str = "33";
const RED: &str = "31";
const DIM: &str = "2";
const BOLD: &str = "1";

#[derive(Debug, Clone, Copy)]
struct Layout {
    disks: usize,
    networks: usize,
    processes: usize,
}

/// Renders snapshots as human-readable text.
///
/// `height` bounds how many lines the output may use (watch mode passes the
/// terminal height; one-shot snapshots pass `usize::MAX`).
pub struct Renderer {
    color: bool,
    width: usize,
    height: usize,
}

impl Renderer {
    pub fn new(color: bool, width: usize, height: usize) -> Self {
        let width = width.clamp(40, 120).saturating_sub(1).max(32);
        Self {
            color,
            width,
            height,
        }
    }

    pub fn render(&self, snapshot: &Snapshot, hint: Option<&str>) -> String {
        let networks = visible_networks(snapshot);
        let layout = self.layout(snapshot, networks.len());
        let mut out = String::new();

        self.header(&mut out, snapshot, hint);
        out.push_str(&self.rule());
        out.push('\n');
        self.metrics(&mut out, snapshot);

        if layout.processes > 0 {
            self.processes(&mut out, snapshot, layout.processes);
        }
        if layout.disks > 0 {
            self.disks(&mut out, snapshot, layout.disks);
        }
        if layout.networks > 0 {
            self.networks(&mut out, &networks[..layout.networks]);
        }

        out
    }

    /// Decide how many rows each section may use so the frame fits the
    /// terminal. Processes get priority, then disks, then network interfaces.
    fn layout(&self, snapshot: &Snapshot, network_count: usize) -> Layout {
        let maximum = Layout {
            disks: snapshot.disks.len().min(MAX_DISKS),
            networks: network_count.min(MAX_NETWORKS),
            processes: snapshot.processes.by_cpu.len(),
        };
        let mut layout = maximum;

        let fits = |layout: &Layout| self.line_count(layout) <= self.height;

        while !fits(&layout) && layout.networks > 1 {
            layout.networks -= 1;
        }
        while !fits(&layout) && layout.disks > 1 {
            layout.disks -= 1;
        }
        while !fits(&layout) && layout.processes > 3 {
            layout.processes -= 1;
        }
        while !fits(&layout) && layout.networks > 0 {
            layout.networks = 0;
        }
        while !fits(&layout) && layout.disks > 0 {
            layout.disks = 0;
        }
        while !fits(&layout) && layout.processes > 0 {
            layout.processes -= 1;
        }

        // Use any leftover rows, preferring more processes.
        loop {
            let mut grew = false;

            if layout.processes < maximum.processes {
                let mut next = layout;
                next.processes += 1;
                if fits(&next) {
                    layout = next;
                    grew = true;
                }
            }
            if layout.disks < maximum.disks {
                let mut next = layout;
                next.disks += 1;
                if fits(&next) {
                    layout = next;
                    grew = true;
                }
            }
            if layout.networks < maximum.networks {
                let mut next = layout;
                next.networks += 1;
                if fits(&next) {
                    layout = next;
                    grew = true;
                }
            }

            if !grew {
                break;
            }
        }

        layout
    }

    fn line_count(&self, layout: &Layout) -> usize {
        // Header (2) + rule (1) + metrics (4) + rule after metrics (1).
        let mut lines = 7;
        if layout.processes > 0 {
            // Rule + title + table header + rows.
            lines += 3 + layout.processes;
        }
        if layout.disks > 0 {
            // Rule + title + rows.
            lines += 2 + layout.disks;
        }
        if layout.networks > 0 {
            lines += 2 + layout.networks;
        }
        lines
    }

    fn header(&self, out: &mut String, snapshot: &Snapshot, hint: Option<&str>) {
        let hint = hint.unwrap_or("");
        let hint_w = hint.chars().count();
        let reserved = if hint_w > 0 { hint_w + 2 } else { 0 };
        let host = format::truncate(
            &snapshot.host.hostname,
            self.width.saturating_sub(12 + reserved).max(6),
        );

        out.push(' ');
        out.push_str(&self.paint(CYAN, "rmonitor"));
        out.push_str(&self.dim(" · "));
        out.push_str(&self.bold(&host));

        if !hint.is_empty() {
            let left_w = 12 + host.chars().count();
            let pad = self.width.saturating_sub(left_w + hint_w);
            if pad >= 1 {
                out.push_str(&" ".repeat(pad));
                out.push_str(&self.dim(hint));
            }
        }
        out.push('\n');

        let mut meta = vec![
            format!("up {}", format::duration(snapshot.uptime_secs)),
            snapshot.host.os.clone(),
            snapshot.host.arch.clone(),
            cpu_summary(snapshot),
        ];
        meta.retain(|part| !part.is_empty());
        let meta = format::truncate(&format!(" {}", meta.join(" · ")), self.width);
        out.push_str(&self.dim(&meta));
        out.push('\n');
    }

    fn metrics(&self, out: &mut String, snapshot: &Snapshot) {
        let mut infos = [
            format!("{:.1}%", snapshot.cpu.usage_percent),
            format!(
                "{} / {} · {:.0}%",
                format::bytes(snapshot.memory.used),
                format::bytes(snapshot.memory.total),
                snapshot.memory.percent
            ),
            format!(
                "{} / {}",
                format::bytes(snapshot.swap.used),
                format::bytes(snapshot.swap.total)
            ),
        ];

        // Keep the values next to the bars instead of stretching them to the
        // far edge of the terminal.
        let available = self.width.saturating_sub(10);
        let info_cap = available.saturating_sub(8).max(8);
        for info in &mut infos {
            *info = format::truncate(info, info_cap);
        }
        let info_w = infos
            .iter()
            .map(|info| info.chars().count())
            .max()
            .unwrap_or(0);
        let bar_w = available.saturating_sub(info_w).clamp(6, METRIC_BAR_MAX);

        let cpu_ratio = ratio(snapshot.cpu.usage_percent);
        self.metric(
            out,
            "CPU",
            cpu_ratio,
            bar_w,
            &infos[0],
            self.severity(cpu_ratio),
        );

        let memory_ratio = ratio(snapshot.memory.percent);
        self.metric(
            out,
            "Memory",
            memory_ratio,
            bar_w,
            &infos[1],
            self.severity(memory_ratio),
        );

        self.metric(
            out,
            "Swap",
            ratio(snapshot.swap.percent),
            bar_w,
            &infos[2],
            CYAN,
        );

        self.load(out, snapshot);
    }

    fn metric(
        &self,
        out: &mut String,
        label: &str,
        value: f32,
        bar_w: usize,
        info: &str,
        color: &str,
    ) {
        let width = LABEL_W;
        let label = format!("{label:<width$}");
        let _ = writeln!(
            out,
            " {}{} {}",
            self.dim(&label),
            self.bar(value, bar_w, color),
            info
        );
    }

    fn load(&self, out: &mut String, snapshot: &Snapshot) {
        let cores = snapshot.cpu.logical_cores.max(1) as f64;
        let load_ratio = snapshot.load.one / cores;
        let values = format!(
            "{:.2}  {:.2}  {:.2}",
            snapshot.load.one, snapshot.load.five, snapshot.load.fifteen
        );
        let values = if load_ratio >= 1.5 {
            self.paint(RED, &values)
        } else if load_ratio >= 0.9 {
            self.paint(YELLOW, &values)
        } else {
            values
        };

        let width = LABEL_W;
        let label = format!("{:<width$}", "Load");
        let _ = writeln!(out, " {} {}", self.dim(&label), values);
    }

    fn processes(&self, out: &mut String, snapshot: &Snapshot, rows: usize) {
        let total = snapshot.processes.total;
        let extra = if rows < total {
            Some(format!("top {rows} of {total}"))
        } else {
            None
        };
        self.section(out, "PROCESSES", extra);

        let fixed = 2 + PID_W + 2 + CPU_W + 2 + MEM_W + 2;
        let name_w = self.width.saturating_sub(fixed).max(6);

        let header = format!(
            "  {:>pid_w$}  {:>cpu_w$}  {:>mem_w$}  {}",
            "PID",
            "CPU%",
            "MEM",
            "NAME",
            pid_w = PID_W,
            cpu_w = CPU_W,
            mem_w = MEM_W
        );
        let _ = writeln!(out, "{}", self.dim(&header));

        for process in snapshot.processes.by_cpu.iter().take(rows) {
            let name = format::truncate(&process.name, name_w);
            let pid = format!("{:>pid_w$}", process.pid, pid_w = PID_W);
            let _ = writeln!(
                out,
                "  {}  {:>cpu_w$.1}  {:>mem_w$}  {}",
                self.dim(&pid),
                process.cpu_percent,
                format::bytes(process.memory),
                name,
                cpu_w = CPU_W,
                mem_w = MEM_W
            );
        }
    }

    fn disks(&self, out: &mut String, snapshot: &Snapshot, rows: usize) {
        let extra =
            (rows < snapshot.disks.len()).then(|| format!("{} of {}", rows, snapshot.disks.len()));
        self.section(out, "DISKS", extra);

        let shown = snapshot.disks.iter().take(rows).collect::<Vec<&DiskInfo>>();
        let labels = shown
            .iter()
            .map(|disk| mount_label(&disk.mount_point))
            .collect::<Vec<_>>();
        let infos = shown
            .iter()
            .map(|disk| {
                format!(
                    "{} / {} · {:.0}%",
                    format::bytes(disk.used),
                    format::bytes(disk.total),
                    disk.percent
                )
            })
            .collect::<Vec<_>>();

        let info_w = infos
            .iter()
            .map(|info| info.chars().count())
            .max()
            .unwrap_or(0);
        let label_w = labels
            .iter()
            .map(|label| label.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(8, 20);
        let bar_w = self
            .width
            .saturating_sub(4 + label_w + info_w)
            .clamp(6, DISK_BAR_MAX);

        for ((disk, label), info) in shown.iter().zip(&labels).zip(&infos) {
            let label = format::truncate(label, label_w);
            let label = format!("{label:<label_w$}");
            let value = ratio(disk.percent);
            let _ = writeln!(
                out,
                "  {} {} {}",
                self.dim(&label),
                self.bar(value, bar_w, self.severity(value)),
                info
            );
        }
    }

    fn networks(&self, out: &mut String, networks: &[&NetworkInfo]) {
        self.section(out, "NETWORK", None);

        let name_w = networks
            .iter()
            .map(|network| network.name.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(6, 12);

        for network in networks {
            let name = format::truncate(&network.name, name_w);
            let name = format!("{name:<name_w$}");
            let _ = writeln!(
                out,
                "  {}  ↓ {}  ↑ {}",
                self.dim(&name),
                format::rate(network.rx_per_sec),
                format::rate(network.tx_per_sec)
            );
        }
    }

    /// Emit the rule that opens a section, then its title.
    fn section(&self, out: &mut String, title: &str, extra: Option<String>) {
        out.push_str(&self.rule());
        out.push('\n');
        out.push(' ');
        out.push_str(&self.bold(title));
        if let Some(extra) = extra {
            out.push(' ');
            out.push_str(&self.dim(&format!("({extra})")));
        }
        out.push('\n');
    }

    fn bar(&self, value: f32, width: usize, color: &str) -> String {
        let value = value.clamp(0.0, 1.0);
        let filled = ((value * width as f32).round() as usize).min(width);
        let full = "█".repeat(filled);
        let empty = "░".repeat(width - filled);

        if !self.color {
            return format!("{full}{empty}");
        }

        let full = self.paint(color, &full);
        if empty.is_empty() {
            full
        } else {
            format!("{}{}", full, self.paint(DIM, &empty))
        }
    }

    fn rule(&self) -> String {
        self.dim(&"─".repeat(self.width))
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color && !code.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn dim(&self, text: &str) -> String {
        self.paint(DIM, text)
    }

    fn bold(&self, text: &str) -> String {
        self.paint(BOLD, text)
    }

    fn severity(&self, value: f32) -> &'static str {
        if value >= 0.85 {
            RED
        } else if value >= 0.60 {
            YELLOW
        } else {
            CYAN
        }
    }
}

fn ratio(percent: f32) -> f32 {
    (percent / 100.0).clamp(0.0, 1.0)
}

fn is_noise_interface(name: &str) -> bool {
    matches!(name, "lo" | "lo0") || name.starts_with("awdl") || name.starts_with("llw")
}

fn visible_networks(snapshot: &Snapshot) -> Vec<&NetworkInfo> {
    snapshot
        .networks
        .iter()
        .filter(|network| !is_noise_interface(&network.name))
        // Hide interfaces that are idle and have barely moved any traffic.
        .filter(|network| {
            network.rx_per_sec + network.tx_per_sec >= 1.0
                || network.rx_total + network.tx_total >= 1024 * 1024
        })
        .collect()
}

/// Use the volume name for external mounts, e.g. `/Volumes/Backup` → `Backup`.
fn mount_label(mount_point: &str) -> String {
    match mount_point.strip_prefix("/Volumes/") {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => mount_point.to_string(),
    }
}

fn cpu_summary(snapshot: &Snapshot) -> String {
    let brand = &snapshot.cpu.brand;
    let logical = snapshot.cpu.logical_cores;
    match snapshot.cpu.physical_cores {
        Some(physical) if physical > 0 && physical != logical => {
            format!("{brand} · {physical} cores ({logical} threads)")
        }
        _ => format!("{brand} · {logical} cores"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::*;

    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;

    fn sample() -> Snapshot {
        Snapshot {
            timestamp: 1_700_000_000,
            uptime_secs: 90_061,
            host: HostInfo {
                hostname: "testbox".to_string(),
                os: "TestOS 1.0".to_string(),
                kernel: "1.0.0".to_string(),
                arch: "x86_64".to_string(),
            },
            cpu: CpuInfo {
                brand: "Test CPU".to_string(),
                logical_cores: 8,
                physical_cores: Some(4),
                usage_percent: 42.5,
                per_core: vec![42.5; 8],
            },
            memory: MemoryInfo {
                total: 16 * GIB,
                used: 8 * GIB,
                available: 8 * GIB,
                percent: 50.0,
            },
            swap: SwapInfo {
                total: 2 * GIB,
                used: 0,
                percent: 0.0,
            },
            load: LoadInfo {
                one: 1.5,
                five: 1.2,
                fifteen: 0.9,
            },
            disks: vec![
                DiskInfo {
                    name: "disk0".to_string(),
                    file_system: "apfs".to_string(),
                    mount_point: "/".to_string(),
                    total: 500 * GIB,
                    used: 250 * GIB,
                    available: 250 * GIB,
                    percent: 50.0,
                },
                DiskInfo {
                    name: "backup".to_string(),
                    file_system: "apfs".to_string(),
                    mount_point: "/Volumes/Backup".to_string(),
                    total: 100 * GIB,
                    used: 90 * GIB,
                    available: 10 * GIB,
                    percent: 90.0,
                },
            ],
            networks: vec![
                NetworkInfo {
                    name: "en0".to_string(),
                    rx_total: 1_000_000,
                    tx_total: 200_000,
                    rx_per_sec: 1024.0,
                    tx_per_sec: 512.0,
                },
                NetworkInfo {
                    name: "lo0".to_string(),
                    rx_total: 99_000_000,
                    tx_total: 99_000_000,
                    rx_per_sec: 4000.0,
                    tx_per_sec: 4000.0,
                },
                NetworkInfo {
                    name: "utun9".to_string(),
                    rx_total: 0,
                    tx_total: 0,
                    rx_per_sec: 0.0,
                    tx_per_sec: 0.0,
                },
            ],
            processes: ProcessSummary {
                total: 100,
                by_cpu: (0..6)
                    .map(|index| ProcessInfo {
                        pid: 4242 + index,
                        name: format!("process-{index}"),
                        cpu_percent: 87.5 - index as f32 * 10.0,
                        memory: (300 - index as u64) * MIB,
                    })
                    .collect(),
                by_memory: Vec::new(),
            },
        }
    }

    fn render(color: bool, width: usize, height: usize) -> String {
        Renderer::new(color, width, height).render(&sample(), None)
    }

    #[test]
    fn renders_expected_content() {
        let output = render(false, 80, usize::MAX);

        assert!(output.contains("rmonitor"));
        assert!(output.contains("testbox"));
        assert!(output.contains("up 1d 1h"));
        assert!(output.contains("42.5%"));
        assert!(output.contains("8 GiB / 16 GiB · 50%"));
        assert!(output.contains("Test CPU · 4 cores (8 threads)"));
        assert!(output.contains("PROCESSES"));
        assert!(output.contains("DISKS"));
        assert!(output.contains("NETWORK"));
        assert!(output.contains("en0"));
        assert!(output.contains("1 KiB/s"));
        assert!(output.contains("process-0"));
        assert!(output.contains("4242"));
        assert!(output.contains("Backup"));
        assert!(!output.contains("lo0"));
        assert!(!output.contains("utun9"));
    }

    #[test]
    fn processes_come_before_disks() {
        let output = render(false, 80, usize::MAX);
        let processes = output.find("PROCESSES").unwrap();
        let disks = output.find("DISKS").unwrap();
        let networks = output.find("NETWORK").unwrap();
        assert!(processes < disks && disks < networks);
    }

    #[test]
    fn fits_small_terminals() {
        for height in [10, 12, 16, 20, 24, 30, 40] {
            let output = render(false, 80, height);
            let lines = output.trim_end_matches('\n').lines().count();
            assert!(
                lines <= height,
                "height {height}: rendered {lines} lines\n{output}"
            );
        }

        let short = render(false, 80, 16);
        assert!(short.contains("PROCESSES"));
        assert!(short.contains("CPU"));

        let tiny = render(false, 80, 10);
        assert!(tiny.contains("CPU"));
        assert!(!tiny.contains("NETWORK"));
    }

    #[test]
    fn keeps_values_next_to_bars() {
        let output = render(false, 120, usize::MAX);
        let cpu = output
            .lines()
            .find(|line| line.trim_start().starts_with("CPU") && line.contains('%'))
            .unwrap();
        // With a capped bar the value ends well before the terminal edge.
        assert!(cpu.chars().count() <= 60, "cpu line too wide: {cpu:?}");
    }

    #[test]
    fn no_ansi_when_color_disabled() {
        let output = render(false, 80, usize::MAX);
        assert!(!output.contains('\x1b'));
    }

    #[test]
    fn ansi_when_color_enabled() {
        let output = render(true, 80, usize::MAX);
        assert!(output.contains("\x1b["));
        assert!(output.contains("\x1b[0m"));
    }

    #[test]
    fn lines_fit_within_width() {
        let output = Renderer::new(false, 80, usize::MAX).render(&sample(), Some("q quit · 1s"));
        for line in output.lines() {
            assert!(
                line.chars().count() <= 79,
                "line too long ({} chars): {line:?}",
                line.chars().count()
            );
        }
    }

    #[test]
    fn hint_is_right_aligned() {
        let output = Renderer::new(false, 80, usize::MAX).render(&sample(), Some("q quit"));
        let header = output.lines().next().unwrap();
        assert!(header.ends_with("q quit"));
        assert!(header.starts_with(" rmonitor · testbox"));
    }

    #[test]
    fn truncates_long_names_and_mounts() {
        let mut snapshot = sample();
        snapshot.processes.by_cpu[0].name = "a".repeat(200);
        snapshot.disks[0].mount_point = "/a/very/long/mount/point".to_string();

        let output = Renderer::new(false, 80, usize::MAX).render(&snapshot, None);
        assert!(output.contains('…'));
        assert!(output.lines().all(|line| line.chars().count() <= 79));
    }
}
