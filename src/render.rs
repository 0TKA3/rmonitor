use std::fmt::Write as _;

use crate::app::{App, Tab};
use crate::collect::{self, DiskInfo, NetworkInfo, ProcessInfo, Snapshot};
use crate::format;

const LABEL_W: usize = 8;
const FIELD_LABEL_W: usize = 13;
const METRIC_BAR_MAX: usize = 28;
const DISK_BAR_MAX: usize = 18;
const MAX_DISKS: usize = 5;
const MAX_NETWORKS: usize = 4;
const PID_W: usize = 7;
const CPU_W: usize = 7;
const MEM_W: usize = 9;
const RATE_W: usize = 10;
const TAB_MIN_WIDTH: usize = 46;
const SPARK_W: usize = 10;
const SPARK_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

const CYAN: &str = "36";
const GREEN: &str = "32";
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
/// `height` bounds how many lines the interactive view may use (watch mode
/// passes the terminal height; one-shot snapshots pass `usize::MAX`).
pub struct Renderer {
    color: bool,
    width: usize,
    height: usize,
    ascii: bool,
}

impl Renderer {
    pub fn new(color: bool, width: usize, height: usize) -> Self {
        let width = width.min(120).saturating_sub(1);
        Self {
            color,
            width,
            height,
            ascii: false,
        }
    }

    pub fn ascii(mut self, ascii: bool) -> Self {
        self.ascii = ascii;
        self
    }

    /// One-shot dashboard used by the `snapshot` command.
    pub fn render(&self, snapshot: &Snapshot, hint: Option<&str>) -> String {
        let networks = collect::overview_networks(snapshot);
        let layout = self.fit(
            snapshot.disks.len(),
            networks.len(),
            snapshot.processes.by_cpu.len(),
            self.height,
            7,
        );
        let processes = snapshot.processes.by_cpu.iter().collect::<Vec<_>>();
        let mut out = String::new();

        out.push_str(&self.title(snapshot, hint, false));
        out.push('\n');
        out.push_str(&self.meta(snapshot));
        out.push('\n');
        out.push_str(&self.rule());
        out.push('\n');
        self.metrics(&mut out, snapshot, &[], &[]);
        self.sections(&mut out, snapshot, &processes, &networks, &layout, None);

        if self.ascii { to_ascii(&out) } else { out }
    }

    /// Interactive frame with a tab bar, selection and detail screens.
    pub fn render_interactive(
        &self,
        snapshot: &Snapshot,
        processes: &[ProcessInfo],
        app: &mut App,
        hint: &str,
    ) -> String {
        let budget = self.height.saturating_sub(5);
        let mut content = if app.help {
            self.help_view()
        } else {
            match app.tab {
                Tab::Overview => self.overview(snapshot, processes, app, budget),
                Tab::Processes => self.processes_view(processes, app, budget),
                Tab::Disks => self.disks_view(snapshot, app, budget),
                Tab::Network => self.network_view(snapshot, app, budget),
            }
        };
        if content.len() > budget {
            content.truncate(budget.saturating_sub(1));
            if budget > 0 {
                content.push(self.dim("  …"));
            }
        }

        let mut lines = Vec::with_capacity(self.height.min(512));
        let hint = if app.paused {
            hint.to_string()
        } else {
            const SPINNER: [char; 4] = ['|', '/', '-', '\\'];
            format!("{hint} {}", SPINNER[app.refreshes % SPINNER.len()])
        };
        lines.push(self.title(snapshot, Some(&hint), app.paused));
        lines.push(self.tab_line(app.tab));
        lines.push(self.meta(snapshot));
        lines.push(self.rule());
        lines.extend(content);

        if self.height > 0 {
            let with_footer = lines.len() < self.height;
            let target = if with_footer {
                self.height - 1
            } else {
                self.height
            };
            while lines.len() < target {
                lines.push(String::new());
            }
            if with_footer {
                lines.push(self.footer(app, processes));
            }
            lines.truncate(self.height);
        }

        let lines = lines
            .into_iter()
            .map(|line| clip_visible(&line, self.width))
            .collect::<Vec<_>>();
        let mut out = lines.join("\n");
        if self.ascii {
            out = to_ascii(&out);
        }
        out.push('\n');
        out
    }

    fn overview(
        &self,
        snapshot: &Snapshot,
        processes: &[ProcessInfo],
        app: &App,
        height: usize,
    ) -> Vec<String> {
        let networks = collect::overview_networks(snapshot);
        let layout = self.fit(
            snapshot.disks.len(),
            networks.len(),
            snapshot.processes.by_cpu.len(),
            height,
            4,
        );
        let sorted = app.sorted_processes(processes);
        let sort_label = format!("{} {}", app.sort_label(), app.sort_direction());

        let mut body = String::new();
        self.metrics(&mut body, snapshot, &app.cpu_history, &app.memory_history);
        self.sections(
            &mut body,
            snapshot,
            &sorted,
            &networks,
            &layout,
            Some(&sort_label),
        );
        body.lines().map(str::to_string).collect()
    }

    fn processes_view(
        &self,
        processes: &[ProcessInfo],
        app: &mut App,
        budget: usize,
    ) -> Vec<String> {
        if app.detail {
            return self.process_detail_view(app);
        }

        let visible = app.visible_rows(processes);
        let total = visible.len();
        let position = if total == 0 {
            0
        } else {
            app.process_list.cursor + 1
        };

        let mut title = format!(
            " {}{}{}",
            self.bold("PROCESSES"),
            self.dim(&format!("  {position}/{total}")),
            self.dim(&format!(" · {} {}", app.sort_label(), app.sort_direction()))
        );
        if app.tree {
            title.push_str(&self.dim(" · tree"));
        }
        if app.mine_only {
            title.push_str(&self.dim(" · mine"));
        }
        if !app.filter.is_empty() {
            let filter = format::truncate(&app.filter, 24);
            let cursor = if app.searching { "▏" } else { "" };
            title.push_str(&self.dim(&format!(" · filter \"{filter}{cursor}\"")));
        }
        let mut lines = vec![title];

        if total == 0 {
            lines.push(self.dim("  no matching processes"));
            return lines;
        }

        let name_w = self.process_name_width();
        lines.push(self.dim(&process_header()));

        let rows = budget.saturating_sub(2);
        app.process_list.scroll(rows);
        for (index, (process, depth)) in visible
            .iter()
            .enumerate()
            .skip(app.process_list.offset)
            .take(rows)
        {
            let name = format!("{}{}", "  ".repeat(*depth), process.name);
            if index == app.process_list.cursor {
                let row = process_row(process, &name, name_w, false);
                lines.push(self.highlight(&row));
            } else {
                lines.push(process_row(process, &name, name_w, self.color));
            }
        }

        lines
    }

    fn disks_view(&self, snapshot: &Snapshot, app: &mut App, budget: usize) -> Vec<String> {
        if app.detail {
            return self.disk_detail_view(snapshot, app);
        }

        let disks = &snapshot.disks;
        let total = disks.len();
        let position = if total == 0 {
            0
        } else {
            app.disk_list.cursor + 1
        };
        let mut lines = vec![format!(
            " {}{}",
            self.bold("DISKS"),
            self.dim(&format!("  {position}/{total} · sorted by mount point"))
        )];

        if total == 0 {
            lines.push(self.dim("  no disks detected"));
            return lines;
        }

        let labels = disks
            .iter()
            .map(|disk| mount_label(&disk.mount_point))
            .collect::<Vec<_>>();
        let sizes = disks
            .iter()
            .map(|disk| format::bytes_pair(disk.used, disk.total))
            .collect::<Vec<_>>();

        let label_w = labels
            .iter()
            .map(|label| format::text_width(label))
            .max()
            .unwrap_or(0)
            .clamp(8, 24);
        let size_w = sizes
            .iter()
            .map(|size| format::text_width(size))
            .max()
            .unwrap_or(0);
        let base = 2 + label_w + 2 + size_w + 2 + 4;
        let show_bar = self.width > base + 8;
        let bar_w = if show_bar {
            (self.width - base - 3).clamp(6, 12)
        } else {
            0
        };

        let header = if show_bar {
            format!(
                "  {:<label_w$}  {:>size_w$}  {} USE",
                "MOUNT",
                "USED / TOTAL",
                " ".repeat(bar_w),
                label_w = label_w,
                size_w = size_w
            )
        } else {
            format!(
                "  {:<label_w$}  {:>size_w$}   USE",
                "MOUNT",
                "USED / TOTAL",
                label_w = label_w,
                size_w = size_w
            )
        };
        lines.push(self.dim(&header));

        let rows = budget.saturating_sub(2);
        app.disk_list.scroll(rows);
        for (index, disk) in disks
            .iter()
            .enumerate()
            .skip(app.disk_list.offset)
            .take(rows)
        {
            let label = format::pad_left(&format::truncate(&labels[index], label_w), label_w);
            let size = format::pad_right(&sizes[index], size_w);
            let value = ratio(disk.percent);
            let percent = format!("{:>4}", format!("{:.0}%", disk.percent));

            let row = |bar: &str| {
                if show_bar {
                    format!("  {label}  {size}  {bar} {percent}")
                } else {
                    format!("  {label}  {size}  {percent}")
                }
            };

            if index == app.disk_list.cursor {
                let bar = bar_chars(value, bar_w);
                lines.push(self.highlight(&row(&bar)));
            } else {
                let bar = self.bar(value, bar_w, self.severity(value));
                lines.push(row(&bar));
            }
        }

        lines
    }

    fn network_view(&self, snapshot: &Snapshot, app: &mut App, budget: usize) -> Vec<String> {
        if app.detail {
            return self.network_detail_view(snapshot, app);
        }

        let networks = collect::tab_networks(snapshot);
        let total = networks.len();
        let position = if total == 0 {
            0
        } else {
            app.network_list.cursor + 1
        };
        let mut lines = vec![format!(
            " {}{}",
            self.bold("NETWORK"),
            self.dim(&format!("  {position}/{total} · sorted by name"))
        )];

        if total == 0 {
            lines.push(self.dim("  no interfaces detected"));
            return lines;
        }

        let name_w = networks
            .iter()
            .map(|network| format::text_width(&network.name))
            .max()
            .unwrap_or(0)
            .clamp(6, 12);
        let rate_w = networks
            .iter()
            .map(|network| {
                format::text_width(&format::rate(network.rx_per_sec))
                    .max(format::text_width(&format::rate(network.tx_per_sec)))
            })
            .max()
            .unwrap_or(8)
            .max(8);

        let with_address = self.width >= 10 + name_w + 2 * rate_w + 10;
        let address_w = if with_address {
            (self.width - (10 + name_w + 2 * rate_w)).clamp(10, 30)
        } else {
            0
        };

        let header = if with_address {
            format!(
                "  {:<name_w$}  {:<address_w$}  {:>rate_w$}  {:>rate_w$}",
                "IFACE",
                "ADDRESS",
                "DOWN",
                "UP",
                name_w = name_w,
                address_w = address_w,
                rate_w = rate_w
            )
        } else {
            format!(
                "  {:<name_w$}  {:>rate_w$}  {:>rate_w$}",
                "IFACE",
                "DOWN",
                "UP",
                name_w = name_w,
                rate_w = rate_w
            )
        };
        lines.push(self.dim(&header));

        let rows = budget.saturating_sub(2);
        app.network_list.scroll(rows);
        for (index, network) in networks
            .iter()
            .enumerate()
            .skip(app.network_list.offset)
            .take(rows)
        {
            let name = format::pad_left(&format::truncate(&network.name, name_w), name_w);
            let down = format::pad_right(&format::rate(network.rx_per_sec), rate_w);
            let up = format::pad_right(&format::rate(network.tx_per_sec), rate_w);
            let address = network
                .addresses
                .iter()
                .find(|address| !address.contains(':'))
                .or_else(|| network.addresses.first())
                .cloned()
                .unwrap_or_else(|| "-".to_string());
            let address =
                format::pad_left(&format::truncate(&address, address_w.max(1)), address_w);

            let row = if with_address {
                format!("  {name}  {address}  {down}  {up}")
            } else {
                format!("  {name}  {down}  {up}")
            };

            if index == app.network_list.cursor {
                lines.push(self.highlight(&row));
            } else {
                lines.push(row);
            }
        }

        lines
    }

    fn process_detail_view(&self, app: &App) -> Vec<String> {
        let Some(detail) = &app.process_detail else {
            return vec![self.dim("  process no longer exists")];
        };

        let title = format!(" PROCESS · {} · {}", detail.pid, detail.name);
        let mut lines = vec![
            self.bold(&format::truncate(&title, self.width)),
            String::new(),
        ];

        let mut fields = vec![
            ("Status", detail.status.clone()),
            ("CPU", format!("{:.1}%", detail.cpu_percent)),
            ("Memory", format::bytes(detail.memory)),
            ("Virtual", format::bytes(detail.virtual_memory)),
            (
                "Parent",
                detail
                    .parent
                    .map(|parent| parent.to_string())
                    .unwrap_or_else(|| "-".to_string()),
            ),
            ("Run time", format::duration(detail.run_time_secs)),
            ("Disk read", format::bytes(detail.disk_read_bytes)),
            ("Disk write", format::bytes(detail.disk_written_bytes)),
            (
                "Executable",
                detail.exe.clone().unwrap_or_else(|| "-".to_string()),
            ),
            ("Command", detail.command.clone()),
        ];
        fields.retain(|(_, value)| !value.is_empty());
        self.push_fields(&mut lines, &fields);
        lines
    }

    fn disk_detail_view(&self, snapshot: &Snapshot, app: &App) -> Vec<String> {
        let Some(disk) = app.selected_disk.as_deref().and_then(|mount| {
            snapshot
                .disks
                .iter()
                .find(|disk| disk.mount_point.as_str() == mount)
        }) else {
            return vec![self.dim("  disk no longer available")];
        };

        let title = format!(" DISK · {}", disk.mount_point);
        let mut lines = vec![
            self.bold(&format::truncate(&title, self.width)),
            String::new(),
        ];

        let flags = disk_flags(disk);
        let fields = vec![
            ("Device", disk.name.clone()),
            ("Filesystem", disk.file_system.clone()),
            ("Kind", disk.kind.clone()),
            ("Flags", flags),
            ("Total", format::bytes(disk.total)),
            ("Used", format::bytes(disk.used)),
            ("Available", format::bytes(disk.available)),
            ("Read total", format::bytes(disk.read_total)),
            ("Write total", format::bytes(disk.written_total)),
        ];
        self.push_fields(&mut lines, &fields);

        let value = ratio(disk.percent);
        let bar_w = self.width.saturating_sub(30).clamp(6, 24);
        let label = self.dim(&format!("{:<label_w$}", "Usage", label_w = FIELD_LABEL_W));
        let percent = format!("{:.0}%", disk.percent);
        lines.push(format!(
            "  {label}  {} {percent}",
            self.bar(value, bar_w, self.severity(value))
        ));
        lines
    }

    fn network_detail_view(&self, snapshot: &Snapshot, app: &App) -> Vec<String> {
        let Some(network) = app.selected_network.as_deref().and_then(|name| {
            snapshot
                .networks
                .iter()
                .find(|network| network.name == name)
        }) else {
            return vec![self.dim("  interface no longer available")];
        };

        let title = format!(" INTERFACE · {}", network.name);
        let mut lines = vec![
            self.bold(&format::truncate(&title, self.width)),
            String::new(),
        ];

        let addresses = if network.addresses.is_empty() {
            "-".to_string()
        } else {
            network.addresses.join(", ")
        };
        let fields = vec![
            ("MAC address", network.mac.clone()),
            ("MTU", network.mtu.to_string()),
            ("Addresses", addresses),
            ("Down rate", format::rate(network.rx_per_sec)),
            ("Up rate", format::rate(network.tx_per_sec)),
            ("Down total", format::bytes(network.rx_total)),
            ("Up total", format::bytes(network.tx_total)),
            ("Packets down", format::count(network.packets_rx)),
            ("Packets up", format::count(network.packets_tx)),
            ("Errors down", format::count(network.errors_rx)),
            ("Errors up", format::count(network.errors_tx)),
        ];
        self.push_fields(&mut lines, &fields);
        lines
    }

    fn push_fields(&self, lines: &mut Vec<String>, fields: &[(&str, String)]) {
        for (label, value) in fields {
            lines.extend(self.field_lines(label, value));
        }
    }

    fn field_lines(&self, label: &str, value: &str) -> Vec<String> {
        let label_w = FIELD_LABEL_W;
        let value_w = self.width.saturating_sub(2 + label_w + 2).max(8);
        let label = format!("{label:<label_w$}");
        let chunks = wrap_text(value, value_w);

        if chunks.is_empty() {
            return vec![format!("  {}  -", self.dim(&label))];
        }

        chunks
            .into_iter()
            .enumerate()
            .map(|(index, chunk)| {
                if index == 0 {
                    format!("  {}  {chunk}", self.dim(&label))
                } else {
                    format!("  {}  {chunk}", " ".repeat(label_w))
                }
            })
            .collect()
    }

    fn title(&self, snapshot: &Snapshot, hint: Option<&str>, paused: bool) -> String {
        let hint = hint.unwrap_or("");
        let paused_label = "PAUSED";
        let right_w = format::text_width(hint)
            + if paused {
                format::text_width(paused_label) + if hint.is_empty() { 0 } else { 3 }
            } else {
                0
            };
        let reserved = if right_w > 0 { right_w + 2 } else { 0 };
        let host = format::truncate(
            &snapshot.host.hostname,
            self.width.saturating_sub(12 + reserved).max(6),
        );

        let mut line = String::new();
        line.push(' ');
        line.push_str(&self.paint(CYAN, "rmonitor"));
        line.push_str(&self.dim(" · "));
        line.push_str(&self.bold(&host));

        if right_w > 0 {
            let left_w = 12 + format::text_width(&host);
            let pad = self.width.saturating_sub(left_w + right_w);
            if pad >= 1 {
                line.push_str(&" ".repeat(pad));
                if paused {
                    line.push_str(&self.paint(YELLOW, paused_label));
                    if !hint.is_empty() {
                        line.push_str(&self.dim(&format!(" · {hint}")));
                    }
                } else {
                    line.push_str(&self.dim(hint));
                }
            }
        }
        line
    }

    fn meta(&self, snapshot: &Snapshot) -> String {
        let mut meta = vec![
            format!("up {}", format::duration(snapshot.uptime_secs)),
            snapshot.host.os.clone(),
            snapshot.host.arch.clone(),
            cpu_summary(snapshot),
        ];
        meta.retain(|part| !part.is_empty());
        self.dim(&format::truncate(
            &format!(" {}", meta.join(" · ")),
            self.width,
        ))
    }

    fn tab_line(&self, active: Tab) -> String {
        if self.width < TAB_MIN_WIDTH {
            let label = format!(" [{}] ", active.label());
            return self.paint("7;1", &label);
        }

        let mut line = String::new();
        for tab in Tab::ALL {
            line.push(' ');
            if tab == active {
                line.push_str(&self.paint("7;1", &format!("[{}]", tab.label())));
            } else {
                line.push_str(&self.dim(tab.label()));
            }
            line.push(' ');
        }
        line
    }

    fn help_view(&self) -> Vec<String> {
        let keys = [
            ("Tab / Shift+Tab, 1-4", "switch tab"),
            ("↑ ↓", "move the selection"),
            ("Shift+↑ ↓", "move ten rows at a time"),
            ("PgUp PgDn, Home End", "jump ten rows / to the ends"),
            ("→ or Enter", "open details"),
            ("← or Esc", "back, or clear the process filter"),
            ("/", "search processes by name or PID"),
            ("s / S", "cycle sort key / reverse direction"),
            ("t", "process tree (Processes tab)"),
            ("u", "only my processes (Processes tab)"),
            ("k", "kill the selected process (Processes tab)"),
            ("y / K / n", "confirm stop / force kill / cancel kill"),
            ("p / P", "pause or resume refreshes"),
            ("r", "refresh now"),
            ("?", "show or hide this help"),
            ("q or Ctrl-C", "quit"),
        ];
        let mut lines = vec![self.bold(" KEYS"), String::new()];
        for (key, action) in keys {
            lines.push(format!("  {key:<26}{action}"));
        }
        lines
    }

    fn footer(&self, app: &App, processes: &[ProcessInfo]) -> String {
        if app.help {
            return self.dim(&format::truncate(" ?/Esc: close · q: quit", self.width));
        }
        if app.confirm_kill {
            let pid = app.kill_pid.unwrap_or(0);
            let self_kill = pid == std::process::id();
            let text = if self_kill {
                " Kill rmonitor itself? y: stop gracefully · K: force kill · n: cancel".to_string()
            } else {
                let name = processes
                    .iter()
                    .find(|process| process.pid == pid)
                    .map(|process| format!(" ({})", process.name))
                    .unwrap_or_default();
                format!(" Kill {pid}{name}? y: stop gracefully · K: force kill · n: cancel")
            };
            let color = if self_kill { RED } else { YELLOW };
            return self.paint(color, &format::truncate(&text, self.width));
        }
        if let Some(notice) = &app.notice {
            let color = if app.notice_is_error { RED } else { GREEN };
            return self.paint(color, &format::truncate(&format!(" {notice}"), self.width));
        }
        if app.searching {
            return self.dim(&format::truncate(
                " type to filter · Enter: apply · Esc: cancel",
                self.width,
            ));
        }

        let pause = if app.paused { "p: resume" } else { "p: pause" };
        let text = match (app.tab, app.detail) {
            (Tab::Processes, true) => {
                format!("←: back · k: kill · Tab: switch · {pause} · q: quit")
            }
            (_, true) => format!("←: back · Tab: switch · {pause} · q: quit"),
            (Tab::Overview, false) => format!("Tab: switch · s: sort · {pause} · q: quit"),
            (Tab::Processes, false) if !app.filter.is_empty() => {
                format!(
                    "↑↓: select · →: details · k: kill · /: edit · s: sort · {pause} · Esc: clear · q: quit"
                )
            }
            (Tab::Processes, false) => {
                format!(
                    "↑↓: select · →: details · k: kill · t: tree · u: mine · /: search · s: sort · {pause} · q: quit"
                )
            }
            (Tab::Disks, false) | (Tab::Network, false) => {
                format!("↑↓: select · →: details · Tab: switch · {pause} · q: quit")
            }
        };
        self.dim(&format::truncate(&format!(" {text}"), self.width))
    }

    fn metrics(
        &self,
        out: &mut String,
        snapshot: &Snapshot,
        cpu_history: &[f32],
        memory_history: &[f32],
    ) {
        let mut infos = [
            with_spark(format!("{:.1}%", snapshot.cpu.usage_percent), cpu_history),
            with_spark(
                format!(
                    "{} / {} · {:.0}%",
                    format::bytes(snapshot.memory.used),
                    format::bytes(snapshot.memory.total),
                    snapshot.memory.percent
                ),
                memory_history,
            ),
            format!(
                "{} / {}",
                format::bytes(snapshot.swap.used),
                format::bytes(snapshot.swap.total)
            ),
        ];

        let available = self.width.saturating_sub(10);
        let info_cap = available.saturating_sub(8).max(8);
        for info in &mut infos {
            *info = format::truncate(info, info_cap);
        }
        let info_w = infos
            .iter()
            .map(|info| format::text_width(info))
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

    fn sections(
        &self,
        out: &mut String,
        snapshot: &Snapshot,
        processes: &[&ProcessInfo],
        networks: &[&NetworkInfo],
        layout: &Layout,
        sort: Option<&str>,
    ) {
        if layout.processes > 0 {
            self.processes(
                out,
                processes,
                snapshot.processes.total,
                layout.processes,
                sort,
            );
        }
        if layout.disks > 0 {
            self.disks(out, snapshot, layout.disks);
        }
        if layout.networks > 0 {
            self.networks(out, &networks[..layout.networks]);
        }
    }

    fn processes(
        &self,
        out: &mut String,
        processes: &[&ProcessInfo],
        total: usize,
        rows: usize,
        sort: Option<&str>,
    ) {
        let mut extra = if rows < total {
            Some(format!("top {rows} of {total}"))
        } else {
            None
        };
        if let Some(sort) = sort {
            extra = Some(match extra {
                Some(extra) => format!("{extra} · by {sort}"),
                None => format!("by {sort}"),
            });
        }
        self.section(out, "PROCESSES", extra);

        let name_w = self.process_name_width();
        let _ = writeln!(out, "{}", self.dim(&process_header()));

        for process in processes.iter().take(rows) {
            let name = format::truncate(&process.name, name_w);
            let pid = format!("{:>pw$}", process.pid, pw = PID_W);
            let _ = writeln!(
                out,
                "  {}  {:>cw$.1}  {:>mw$}  {:>rw$}  {:>rw$}  {}",
                self.dim(&pid),
                process.cpu_percent,
                format::bytes(process.memory),
                format::rate(process.disk_read_per_sec),
                format::rate(process.disk_written_per_sec),
                name,
                cw = CPU_W,
                mw = MEM_W,
                rw = RATE_W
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
            .map(|info| format::text_width(info))
            .max()
            .unwrap_or(0);
        let label_w = labels
            .iter()
            .map(|label| format::text_width(label))
            .max()
            .unwrap_or(0)
            .clamp(8, 20);
        let bar_w = self
            .width
            .saturating_sub(4 + label_w + info_w)
            .clamp(6, DISK_BAR_MAX);

        for ((disk, label), info) in shown.iter().zip(&labels).zip(&infos) {
            let label = format::pad_left(&format::truncate(label, label_w), label_w);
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
            .map(|network| format::text_width(&network.name))
            .max()
            .unwrap_or(0)
            .clamp(6, 12);

        for network in networks {
            let name = format::pad_left(&format::truncate(&network.name, name_w), name_w);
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

    /// Fit sections into `height` lines. `base` counts the lines that are
    /// always present (metrics and, for snapshots, the header).
    fn fit(
        &self,
        disk_count: usize,
        network_count: usize,
        process_count: usize,
        height: usize,
        base: usize,
    ) -> Layout {
        let maximum = Layout {
            disks: disk_count.min(MAX_DISKS),
            networks: network_count.min(MAX_NETWORKS),
            processes: process_count,
        };
        let mut layout = maximum;

        let fits = |layout: &Layout| self.line_count(layout, base) <= height;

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

    fn line_count(&self, layout: &Layout, base: usize) -> usize {
        let mut lines = base;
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

    fn process_name_width(&self) -> usize {
        let fixed = 2 + PID_W + 2 + CPU_W + 2 + MEM_W + 2 + RATE_W + 2 + RATE_W + 2;
        self.width.saturating_sub(fixed).max(6)
    }

    fn bar(&self, value: f32, width: usize, color: &str) -> String {
        let chars = bar_chars(value, width);
        if !self.color || width == 0 {
            return chars;
        }

        let value = value.clamp(0.0, 1.0);
        let filled = ((value * width as f32).round() as usize).min(width);
        let full = self.paint(color, &"█".repeat(filled));
        let empty = "░".repeat(width - filled);
        if empty.is_empty() {
            full
        } else {
            format!("{}{}", full, self.paint(DIM, &empty))
        }
    }

    fn highlight(&self, plain: &str) -> String {
        let padding = " ".repeat(self.width.saturating_sub(format::text_width(plain)));
        let padded = format!("{plain}{padding}");
        if self.color {
            self.paint("7;1", &padded)
        } else {
            let mut text = plain.to_string();
            if !text.is_empty() {
                text.replace_range(0..1, "▸");
            }
            text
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

/// Keep at most `width` visible characters, leaving ANSI color sequences intact.
fn clip_visible(line: &str, width: usize) -> String {
    let mut out = String::with_capacity(line.len());
    let mut visible = 0;
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            out.push(ch);
            for next in chars.by_ref() {
                out.push(next);
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        let ch_width = format::char_width(ch);
        if visible + ch_width > width {
            if out.contains('\x1b') {
                out.push_str("\x1b[0m");
            }
            break;
        }
        out.push(ch);
        visible += ch_width;
    }
    out
}

/// Swap the Unicode symbols used for bars, rules and arrows for one-column
/// ASCII look-alikes.
fn to_ascii(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '█' => '#',
            '░' => '.',
            '─' => '-',
            '▸' | '→' => '>',
            '←' => '<',
            '↑' => '^',
            '↓' => 'v',
            '·' | '▏' => '|',
            '▁' => '_',
            '▂' => '.',
            '▃' => '-',
            '▄' => '=',
            '▅' => '+',
            '▆' => '*',
            '▇' => '%',
            '…' => '~',
            _ => ch,
        })
        .collect()
}

fn ratio(percent: f32) -> f32 {
    (percent / 100.0).clamp(0.0, 1.0)
}

/// Append the last few samples as a sparkline; empty history adds nothing.
fn with_spark(text: String, history: &[f32]) -> String {
    let recent = &history[history.len().saturating_sub(SPARK_W)..];
    if recent.is_empty() {
        return text;
    }
    let spark = recent
        .iter()
        .map(|value| SPARK_LEVELS[(ratio(*value) * 7.0).round() as usize])
        .collect::<String>();
    format!("{text} {spark}")
}

fn bar_chars(value: f32, width: usize) -> String {
    let value = value.clamp(0.0, 1.0);
    let filled = ((value * width as f32).round() as usize).min(width);
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

fn process_header() -> String {
    format!(
        "  {:>pw$}  {:>cw$}  {:>mw$}  {:>rw$}  {:>rw$}  NAME",
        "PID",
        "CPU%",
        "MEM",
        "READ/s",
        "WRITE/s",
        pw = PID_W,
        cw = CPU_W,
        mw = MEM_W,
        rw = RATE_W
    )
}

fn process_row(process: &ProcessInfo, name: &str, name_w: usize, paint_cpu: bool) -> String {
    let cpu = format!("{:>cw$.1}", process.cpu_percent, cw = CPU_W);
    let cpu = if paint_cpu {
        paint(cpu_severity(process.cpu_percent), &cpu)
    } else {
        cpu
    };
    format!(
        "  {:>pw$}  {cpu}  {:>mw$}  {:>rw$}  {:>rw$}  {}",
        process.pid,
        format::bytes(process.memory),
        format::rate(process.disk_read_per_sec),
        format::rate(process.disk_written_per_sec),
        format::truncate(name, name_w),
        pw = PID_W,
        mw = MEM_W,
        rw = RATE_W
    )
}

/// Color for a process CPU value: hot processes stand out in the list.
fn cpu_severity(percent: f32) -> &'static str {
    if percent >= 80.0 {
        RED
    } else if percent >= 25.0 {
        YELLOW
    } else {
        ""
    }
}

fn paint(code: &str, text: &str) -> String {
    if code.is_empty() {
        text.to_string()
    } else {
        format!("\x1b[{code}m{text}\x1b[0m")
    }
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }

    let mut lines = Vec::new();
    let mut current = String::new();

    for word in text.split_whitespace() {
        let word_w = word.chars().count();
        if !current.is_empty() && current.chars().count() + 1 + word_w <= width {
            current.push(' ');
            current.push_str(word);
            continue;
        }
        if !current.is_empty() {
            lines.push(std::mem::take(&mut current));
        }
        if word_w <= width {
            current.push_str(word);
            continue;
        }

        // Long words (usually paths) break after a path separator when possible.
        let mut rest = word.chars().collect::<Vec<_>>();
        while rest.len() > width {
            let split = rest[..width]
                .iter()
                .rposition(|ch| *ch == '/' || *ch == '-')
                .map(|index| index + 1)
                .unwrap_or(width);
            lines.push(rest.drain(..split).collect());
        }
        current = rest.into_iter().collect();
    }

    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Use the volume name for external mounts, e.g. `/Volumes/Backup` → `Backup`.
fn mount_label(mount_point: &str) -> String {
    match mount_point.strip_prefix("/Volumes/") {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => mount_point.to_string(),
    }
}

fn disk_flags(disk: &DiskInfo) -> String {
    let mut flags = Vec::new();
    if disk.removable {
        flags.push("removable");
    }
    if disk.read_only {
        flags.push("read-only");
    }
    if flags.is_empty() {
        "-".to_string()
    } else {
        flags.join(", ")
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
            schema_version: SCHEMA_VERSION,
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
                    kind: "SSD".to_string(),
                    removable: false,
                    read_only: false,
                    total: 500 * GIB,
                    used: 250 * GIB,
                    available: 250 * GIB,
                    read_total: 12 * GIB,
                    written_total: 4 * GIB,
                    percent: 50.0,
                },
                DiskInfo {
                    name: "backup".to_string(),
                    file_system: "apfs".to_string(),
                    mount_point: "/Volumes/Backup".to_string(),
                    kind: "HDD".to_string(),
                    removable: true,
                    read_only: false,
                    total: 100 * GIB,
                    used: 90 * GIB,
                    available: 10 * GIB,
                    read_total: 0,
                    written_total: 0,
                    percent: 90.0,
                },
            ],
            networks: vec![
                NetworkInfo {
                    name: "en0".to_string(),
                    mac: "aa:bb:cc:dd:ee:ff".to_string(),
                    mtu: 1500,
                    addresses: vec!["192.168.1.5/24".to_string()],
                    rx_total: 1_000_000,
                    tx_total: 200_000,
                    rx_per_sec: 1024.0,
                    tx_per_sec: 512.0,
                    packets_rx: 12_345,
                    packets_tx: 6_789,
                    errors_rx: 0,
                    errors_tx: 0,
                },
                NetworkInfo {
                    name: "lo0".to_string(),
                    mac: "-".to_string(),
                    mtu: 16384,
                    addresses: vec![],
                    rx_total: 99_000_000,
                    tx_total: 99_000_000,
                    rx_per_sec: 4000.0,
                    tx_per_sec: 4000.0,
                    packets_rx: 1,
                    packets_tx: 1,
                    errors_rx: 0,
                    errors_tx: 0,
                },
                NetworkInfo {
                    name: "utun9".to_string(),
                    mac: "-".to_string(),
                    mtu: 0,
                    addresses: vec![],
                    rx_total: 0,
                    tx_total: 0,
                    rx_per_sec: 0.0,
                    tx_per_sec: 0.0,
                    packets_rx: 0,
                    packets_tx: 0,
                    errors_rx: 0,
                    errors_tx: 0,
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
                        disk_read: index as u64 * 10 * MIB,
                        disk_written: index as u64 * 4 * MIB,
                        parent: None,
                        user: String::new(),
                        disk_read_per_sec: 0.0,
                        disk_written_per_sec: 0.0,
                        start_time: 0,
                    })
                    .collect(),
                by_memory: Vec::new(),
            },
        }
    }

    fn process_list() -> Vec<ProcessInfo> {
        sample().processes.by_cpu
    }

    fn detail() -> ProcessDetail {
        ProcessDetail {
            pid: 4242,
            name: "process-0".to_string(),
            status: "Sleeping".to_string(),
            cpu_percent: 87.5,
            memory: 300 * MIB,
            virtual_memory: 2 * GIB,
            parent: Some(1),
            run_time_secs: 3_725,
            exe: Some("/usr/local/bin/process-0".to_string()),
            command: "/usr/local/bin/process-0 --serve --port 8080".to_string(),
            disk_read_bytes: 10 * MIB,
            disk_written_bytes: 2 * MIB,
        }
    }

    fn render(color: bool, width: usize, height: usize) -> String {
        Renderer::new(color, width, height).render(&sample(), None)
    }

    fn render_tab(tab: Tab, height: usize) -> String {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(tab);
        app.sync(&snapshot, &processes);
        Renderer::new(false, 80, height)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s")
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
        assert!(format::text_width(cpu) <= 60, "cpu line too wide: {cpu:?}");
    }

    #[test]
    fn overview_shows_recent_history_as_sparklines() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.sync(&snapshot, &processes);
        app.cpu_history = vec![0.0, 50.0, 100.0];

        let output = Renderer::new(false, 80, 40)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("▁▅█"), "{output}");
    }

    #[test]
    fn sparkline_is_skipped_without_history() {
        assert_eq!(with_spark("x".to_string(), &[]), "x");
        assert_eq!(with_spark("x".to_string(), &[0.0, 100.0]), "x ▁█");
        assert_eq!(
            to_ascii(&with_spark("x".to_string(), &[0.0, 100.0])),
            "x _#"
        );
    }

    #[test]
    fn ascii_mode_uses_only_ascii_symbols() {
        let output = Renderer::new(false, 80, usize::MAX)
            .ascii(true)
            .render(&sample(), None);
        assert!(output.is_ascii(), "{output}");
        assert!(output.contains('#'));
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
                format::text_width(line) <= 79,
                "line too long ({} chars): {line:?}",
                format::text_width(line)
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
        assert!(output.lines().all(|line| format::text_width(line) <= 79));
    }

    #[test]
    fn wide_labels_do_not_shift_the_columns() {
        let disks_row = |mount: &str| {
            let mut snapshot = sample();
            snapshot.disks[0].mount_point = mount.to_string();
            let processes = process_list();
            let mut app = App::new();
            app.set_tab(Tab::Disks);
            app.sync(&snapshot, &processes);
            let output = Renderer::new(false, 80, 24)
                .render_interactive(&snapshot, &processes, &mut app, "every 1s");
            let row = output
                .lines()
                .find(|line| line.contains("250 / 500 GiB"))
                .expect("disk row is rendered")
                .to_string();
            format::text_width(&row)
        };

        // "日本" and "abcd" both take four columns and are padded to the same
        // label width, so the rows must be exactly as wide.
        assert_eq!(disks_row("/Volumes/日本"), disks_row("/Volumes/abcd"));
    }

    #[test]
    fn interactive_shows_tab_bar_and_selection() {
        let output = render_tab(Tab::Processes, 24);
        assert!(output.contains("[Processes]"));
        assert!(output.contains("→: details"));
        assert!(output.contains('▸'));
        assert!(output.contains("1/6"));
    }

    #[test]
    fn interactive_lines_fit_narrow_terminals() {
        let snapshot = sample();
        let processes = process_list();
        for columns in 20..=80 {
            for tab in Tab::ALL {
                let mut app = App::new();
                app.set_tab(tab);
                app.sync(&snapshot, &processes);
                let output = Renderer::new(false, columns, 24)
                    .render_interactive(&snapshot, &processes, &mut app, "every 1s");
                for line in output.lines() {
                    assert!(
                        format::text_width(line) < columns,
                        "tab {tab:?} columns {columns}: {line:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn interactive_tabs_fit_height() {
        for tab in Tab::ALL {
            for height in [10, 12, 16, 20, 24, 30, 40] {
                let output = render_tab(tab, height);
                let lines = output.trim_end_matches('\n').lines().count();
                assert!(
                    lines <= height,
                    "tab {tab:?} height {height}: rendered {lines} lines\n{output}"
                );
            }
        }
    }

    #[test]
    fn kill_prompt_names_the_process() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        assert!(app.request_kill(&processes));

        let output = Renderer::new(false, 100, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("Kill 4242 (process-0)?"));
    }

    #[test]
    fn hot_processes_are_colored_outside_the_selection() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        app.move_selection(1, &snapshot, &processes);

        let output = Renderer::new(true, 90, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("\x1b[31m   87.5\x1b[0m"));
        assert!(output.contains("\x1b[33m   67.5\x1b[0m"));
    }

    #[test]
    fn help_screen_lists_keys() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        app.help = true;

        let output = Renderer::new(false, 90, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("KEYS"));
        assert!(output.contains("kill the selected process"));
        assert!(output.contains("?/Esc: close"));
    }

    #[test]
    fn process_list_footer_offers_kill() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);

        let output = Renderer::new(false, 100, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("k: kill"));
    }

    #[test]
    fn process_detail_shows_fields() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        assert!(app.open_detail());
        app.process_detail = Some(detail());

        let output = Renderer::new(false, 80, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("PROCESS · 4242"));
        assert!(output.contains("Status"));
        assert!(output.contains("Sleeping"));
        assert!(output.contains("Executable"));
        assert!(output.contains("Command"));
        assert!(output.contains("←: back"));
        assert!(output.trim_end().lines().count() <= 24);
    }

    #[test]
    fn disk_detail_shows_fields() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Disks);
        app.sync(&snapshot, &processes);
        assert!(app.open_detail());

        let output = Renderer::new(false, 80, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("DISK · /"));
        assert!(output.contains("Filesystem"));
        assert!(output.contains("Kind"));
        assert!(output.contains("Usage"));
    }

    #[test]
    fn network_detail_shows_fields() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Network);
        app.sync(&snapshot, &processes);
        assert!(app.open_detail());

        let output = Renderer::new(false, 80, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("INTERFACE · en0"));
        assert!(output.contains("MAC address"));
        assert!(output.contains("Packets down"));
        assert!(output.contains("12,345"));
    }

    #[test]
    fn network_tab_skips_loopback() {
        let output = render_tab(Tab::Network, 24);
        assert!(output.contains("en0"));
        assert!(output.contains("utun9"));
        assert!(!output.contains("lo0"));
    }

    #[test]
    fn clips_wide_characters_by_columns() {
        assert_eq!(clip_visible("日本語", 3), "日");
        assert_eq!(clip_visible("日本語", 4), "日本");
    }

    #[test]
    fn clips_lines_without_breaking_color_codes() {
        assert_eq!(clip_visible("abcdef", 3), "abc");
        assert_eq!(clip_visible("abc", 3), "abc");
        assert_eq!(clip_visible("\x1b[1mabcdef\x1b[0m", 3), "\x1b[1mabc\x1b[0m");
        assert_eq!(clip_visible("\x1b[7;1mab\x1b[0m", 5), "\x1b[7;1mab\x1b[0m");
    }

    #[test]
    fn wraps_long_words_at_separators() {
        let path = "/Applications/Firefox.app/Contents/MacOS/Firefox";
        let lines = wrap_text(path, 20);
        assert!(lines.iter().all(|line| format::text_width(line) <= 20));
        assert_eq!(lines.join(""), path);
    }

    #[test]
    fn process_tab_shows_sort_and_filter() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        app.start_search();
        app.push_search('1', &processes);
        app.apply_search();

        let output = Renderer::new(false, 90, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("CPU ↓"));
        assert!(output.contains("filter \"1\""));
        assert!(output.contains("1/1"));
    }

    #[test]
    fn searching_shows_hints_and_empty_state() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        app.start_search();
        for ch in "zzz".chars() {
            app.push_search(ch, &processes);
        }

        let output = Renderer::new(false, 90, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("type to filter"));
        assert!(output.contains("no matching processes"));
        assert!(output.contains("filter \"zzz▏\""));
    }

    #[test]
    fn overview_uses_selected_sort() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.sort = crate::app::SortKey::Memory;
        app.descending = true;
        app.sync(&snapshot, &processes);

        let output = Renderer::new(false, 90, 30)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("by memory ↓"));
    }

    #[test]
    fn kill_confirmation_is_shown_in_footer() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        assert!(app.open_detail());
        app.process_detail = Some(detail());
        assert!(app.request_kill(&processes));

        let output = Renderer::new(false, 90, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("Kill 4242 (process-0)?"));
        assert!(output.contains("force kill"));
        assert!(output.contains("n: cancel"));
    }

    #[test]
    fn kill_notice_is_shown_in_footer() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        app.notice = Some("asked 4242 to stop".to_string());

        let output = Renderer::new(false, 90, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("asked 4242 to stop"));
    }

    #[test]
    fn paused_view_is_labelled_and_keeps_navigation_hints() {
        let snapshot = sample();
        let processes = process_list();
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        app.toggle_pause();

        let output = Renderer::new(false, 90, 24)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");

        let header = output.lines().next().unwrap();
        assert!(header.contains("PAUSED"), "{header}");
        assert!(header.ends_with("PAUSED · every 1s"), "{header}");
        assert!(output.contains("p: resume"));
        assert!(output.contains("→: details"));
        assert!(output.lines().all(|line| format::text_width(line) <= 89));
    }

    #[test]
    fn selected_process_row_scrolls_into_view() {
        let snapshot = sample();
        let mut processes = process_list();
        for index in 0..40 {
            processes.push(ProcessInfo {
                pid: 10_000 + index,
                name: format!("extra-{index}"),
                cpu_percent: 1.0,
                memory: MIB,
                disk_read: 0,
                disk_written: 0,
                parent: None,
                user: String::new(),
                disk_read_per_sec: 0.0,
                disk_written_per_sec: 0.0,
                start_time: 0,
            });
        }
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        for _ in 0..30 {
            app.move_selection(1, &snapshot, &processes);
        }

        let output = Renderer::new(false, 80, 16)
            .render_interactive(&snapshot, &processes, &mut app, "every 1s");
        assert!(output.contains("31/46"));
        assert!(output.contains("▸"));
    }
}
