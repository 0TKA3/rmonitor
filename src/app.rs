use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::collect::{DiskInfo, NetworkInfo, ProcessDetail, ProcessInfo, Snapshot, tab_networks};

const NOTICE_TTL: Duration = Duration::from_secs(4);
const HISTORY_LEN: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Overview,
    Processes,
    Disks,
    Network,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Overview, Tab::Processes, Tab::Disks, Tab::Network];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Processes => "Processes",
            Tab::Disks => "Disks",
            Tab::Network => "Network",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Cpu,
    Memory,
    DiskRead,
    DiskWrite,
    Name,
    Pid,
}

impl SortKey {
    pub const ALL: [SortKey; 6] = [
        SortKey::Cpu,
        SortKey::Memory,
        SortKey::DiskRead,
        SortKey::DiskWrite,
        SortKey::Name,
        SortKey::Pid,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Cpu => "CPU",
            SortKey::Memory => "memory",
            SortKey::DiskRead => "disk read",
            SortKey::DiskWrite => "disk write",
            SortKey::Name => "name",
            SortKey::Pid => "PID",
        }
    }

    /// Numeric keys are most useful highest-first, text keys A→Z.
    pub fn default_descending(self) -> bool {
        !matches!(self, SortKey::Name | SortKey::Pid)
    }

    pub fn next(self) -> Self {
        let index = Self::ALL.iter().position(|key| *key == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

/// Cursor and scroll position for one list.
#[derive(Debug, Default)]
pub struct ListState {
    pub cursor: usize,
    pub offset: usize,
}

impl ListState {
    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            self.cursor = 0;
            self.offset = 0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }

    pub fn move_by(&mut self, delta: isize, len: usize) {
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let last = len as isize - 1;
        self.cursor = (self.cursor as isize + delta).clamp(0, last) as usize;
    }

    pub fn jump(&mut self, end: bool, len: usize) {
        self.cursor = if end { len.saturating_sub(1) } else { 0 };
    }

    /// Scroll just enough to keep the cursor inside `rows` visible lines.
    pub fn scroll(&mut self, rows: usize) {
        if rows == 0 {
            self.offset = self.cursor;
            return;
        }
        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if self.cursor >= self.offset + rows {
            self.offset = self.cursor + 1 - rows;
        }
        self.offset = self.offset.min(self.cursor);
    }
}

/// Interactive watch state: active tab, selections, scroll offsets, search,
/// sorting and the currently open detail screen.
pub struct App {
    pub tab: Tab,
    pub detail: bool,
    pub process_list: ListState,
    pub disk_list: ListState,
    pub network_list: ListState,
    pub selected_process: Option<u32>,
    pub selected_disk: Option<String>,
    pub selected_network: Option<String>,
    pub process_detail: Option<ProcessDetail>,
    pub sort: SortKey,
    pub descending: bool,
    pub filter: String,
    filter_before_search: String,
    pub tree: bool,
    pub mine_only: bool,
    pub help: bool,
    pub refreshes: usize,
    pub current_user: String,
    pub searching: bool,
    pub confirm_kill: bool,
    pub kill_pid: Option<u32>,
    pub kill_start: u64,
    pub paused: bool,
    pub notice: Option<String>,
    pub notice_is_error: bool,
    notice_until: Option<Instant>,
    /// Recent CPU and memory percentages, oldest first, for the overview sparklines.
    pub cpu_history: Vec<f32>,
    pub memory_history: Vec<f32>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            tab: Tab::Overview,
            detail: false,
            process_list: ListState::default(),
            disk_list: ListState::default(),
            network_list: ListState::default(),
            selected_process: None,
            selected_disk: None,
            selected_network: None,
            process_detail: None,
            sort: SortKey::Cpu,
            descending: true,
            filter: String::new(),
            filter_before_search: String::new(),
            tree: true,
            mine_only: false,
            help: false,
            refreshes: 0,
            current_user: String::new(),
            searching: false,
            confirm_kill: false,
            kill_pid: None,
            kill_start: 0,
            paused: false,
            notice: None,
            notice_is_error: false,
            notice_until: None,
            cpu_history: Vec::new(),
            memory_history: Vec::new(),
        }
    }
}

impl App {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.detail = false;
        self.process_detail = None;
        self.confirm_kill = false;
        self.kill_pid = None;
        self.searching = false;
    }

    pub fn next_tab(&mut self) {
        self.set_tab(self.tab.next());
    }

    pub fn prev_tab(&mut self) {
        self.set_tab(self.tab.prev());
    }

    /// Reconcile selections with fresh data: keep the same process/disk/interface
    /// selected even when sorting or the list itself changes.
    pub fn sync(&mut self, snapshot: &Snapshot, processes: &[ProcessInfo]) {
        self.sync_process_selection(processes);

        if let Some(mount) = self.selected_disk.as_deref()
            && let Some(index) = snapshot
                .disks
                .iter()
                .position(|disk| disk.mount_point == mount)
        {
            self.disk_list.cursor = index;
        }
        self.select_disk(&snapshot.disks);

        let networks = tab_networks(snapshot);
        if let Some(name) = self.selected_network.as_deref()
            && let Some(index) = networks.iter().position(|network| network.name == name)
        {
            self.network_list.cursor = index;
        }
        self.select_network(&networks);

        if let Some(pid) = self.kill_pid
            && Some(pid) != self.selected_process
        {
            self.cancel_kill();
        }
    }

    fn sync_process_selection(&mut self, processes: &[ProcessInfo]) {
        let previous = self.selected_process;
        let visible = self.visible_processes(processes);
        if let Some(pid) = self.selected_process
            && let Some(index) = visible.iter().position(|process| process.pid == pid)
        {
            self.process_list.cursor = index;
        }
        self.select_process(&visible);

        if let Some(pid) = previous
            && self.detail
            && self.selected_process != Some(pid)
        {
            self.close_detail();
            self.set_notice(format!("process {pid} exited"), false);
        }
    }

    fn select_process(&mut self, visible: &[&ProcessInfo]) {
        self.process_list.clamp(visible.len());
        self.selected_process = visible
            .get(self.process_list.cursor)
            .map(|process| process.pid);
    }

    fn select_disk(&mut self, disks: &[DiskInfo]) {
        self.disk_list.clamp(disks.len());
        self.selected_disk = disks
            .get(self.disk_list.cursor)
            .map(|disk| disk.mount_point.clone());
    }

    fn select_network(&mut self, networks: &[&NetworkInfo]) {
        self.network_list.clamp(networks.len());
        self.selected_network = networks
            .get(self.network_list.cursor)
            .map(|network| network.name.clone());
    }

    /// All processes in the current sort order, ignoring the search filter.
    pub fn sorted_processes<'a>(&self, processes: &'a [ProcessInfo]) -> Vec<&'a ProcessInfo> {
        let mut list = processes.iter().collect::<Vec<_>>();
        self.sort_processes(&mut list);
        list
    }

    /// Processes matching the search filter, in the current sort order.
    pub fn visible_processes<'a>(&self, processes: &'a [ProcessInfo]) -> Vec<&'a ProcessInfo> {
        self.visible_rows(processes)
            .into_iter()
            .map(|(process, _)| process)
            .collect()
    }

    /// Visible processes with their depth in the tree view (0 for a flat list).
    pub fn visible_rows<'a>(&self, processes: &'a [ProcessInfo]) -> Vec<(&'a ProcessInfo, usize)> {
        let needle = self.filter.to_lowercase();
        let pid_needle = self.filter.trim();
        let mut list = processes
            .iter()
            .filter(|process| {
                if needle.is_empty() {
                    return true;
                }
                process.name.to_lowercase().contains(&needle)
                    || (!pid_needle.is_empty() && process.pid.to_string().contains(pid_needle))
            })
            .filter(|process| !self.mine_only || process.user == self.current_user)
            .collect::<Vec<_>>();
        self.sort_processes(&mut list);
        if self.tree {
            tree_rows(list)
        } else {
            list.into_iter().map(|process| (process, 0)).collect()
        }
    }

    pub fn toggle_tree(&mut self, processes: &[ProcessInfo]) {
        self.tree = !self.tree;
        self.sync_process_selection(processes);
    }

    pub fn toggle_mine(&mut self, processes: &[ProcessInfo]) {
        self.mine_only = !self.mine_only;
        self.sync_process_selection(processes);
    }

    fn sort_processes(&self, list: &mut [&ProcessInfo]) {
        list.sort_by(|a, b| {
            let order = match self.sort {
                SortKey::Cpu => a.cpu_percent.total_cmp(&b.cpu_percent),
                SortKey::Memory => a.memory.cmp(&b.memory),
                SortKey::DiskRead => a.disk_read_per_sec.total_cmp(&b.disk_read_per_sec),
                SortKey::DiskWrite => a.disk_written_per_sec.total_cmp(&b.disk_written_per_sec),
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Pid => a.pid.cmp(&b.pid),
            };
            let order = if self.descending {
                order.reverse()
            } else {
                order
            };
            order.then_with(|| a.pid.cmp(&b.pid))
        });
    }

    pub fn sort_label(&self) -> &'static str {
        self.sort.label()
    }

    pub fn sort_direction(&self) -> &'static str {
        if self.descending { "↓" } else { "↑" }
    }

    pub fn cycle_sort(&mut self, processes: &[ProcessInfo]) {
        self.sort = self.sort.next();
        self.descending = self.sort.default_descending();
        self.sync_process_selection(processes);
    }

    pub fn toggle_sort_direction(&mut self, processes: &[ProcessInfo]) {
        self.descending = !self.descending;
        self.sync_process_selection(processes);
    }

    pub fn start_search(&mut self) {
        self.searching = true;
        self.confirm_kill = false;
        self.filter_before_search = self.filter.clone();
    }

    pub fn push_search(&mut self, ch: char, processes: &[ProcessInfo]) {
        self.filter.push(ch);
        self.sync_process_selection(processes);
    }

    pub fn backspace_search(&mut self, processes: &[ProcessInfo]) {
        self.filter.pop();
        self.sync_process_selection(processes);
    }

    pub fn apply_search(&mut self) {
        self.searching = false;
    }

    /// Leave search mode, restoring the filter that was active before `/`.
    pub fn cancel_search(&mut self, processes: &[ProcessInfo]) {
        self.searching = false;
        self.filter = self.filter_before_search.clone();
        self.sync_process_selection(processes);
    }

    pub fn clear_filter(&mut self, processes: &[ProcessInfo]) {
        self.filter.clear();
        self.sync_process_selection(processes);
    }

    pub fn move_selection(&mut self, delta: isize, snapshot: &Snapshot, processes: &[ProcessInfo]) {
        if self.detail {
            return;
        }

        match self.tab {
            Tab::Overview => {}
            Tab::Processes => {
                let visible = self.visible_processes(processes);
                self.process_list.move_by(delta, visible.len());
                self.select_process(&visible);
            }
            Tab::Disks => {
                self.disk_list.move_by(delta, snapshot.disks.len());
                self.select_disk(&snapshot.disks);
            }
            Tab::Network => {
                let networks = tab_networks(snapshot);
                self.network_list.move_by(delta, networks.len());
                self.select_network(&networks);
            }
        }
    }

    pub fn jump_selection(&mut self, end: bool, snapshot: &Snapshot, processes: &[ProcessInfo]) {
        if self.detail {
            return;
        }

        match self.tab {
            Tab::Overview => {}
            Tab::Processes => {
                let visible = self.visible_processes(processes);
                self.process_list.jump(end, visible.len());
                self.select_process(&visible);
            }
            Tab::Disks => {
                self.disk_list.jump(end, snapshot.disks.len());
                self.select_disk(&snapshot.disks);
            }
            Tab::Network => {
                let networks = tab_networks(snapshot);
                self.network_list.jump(end, networks.len());
                self.select_network(&networks);
            }
        }
    }

    pub fn open_detail(&mut self) -> bool {
        if self.tab == Tab::Overview || self.detail || self.searching {
            return false;
        }
        let has_selection = match self.tab {
            Tab::Overview => false,
            Tab::Processes => self.selected_process.is_some(),
            Tab::Disks => self.selected_disk.is_some(),
            Tab::Network => self.selected_network.is_some(),
        };
        if !has_selection {
            return false;
        }
        self.detail = true;
        true
    }

    pub fn close_detail(&mut self) {
        self.detail = false;
        self.process_detail = None;
        self.confirm_kill = false;
        self.kill_pid = None;
    }

    pub fn request_kill(&mut self, processes: &[ProcessInfo]) -> bool {
        if self.tab != Tab::Processes {
            return false;
        }
        let Some(pid) = self.selected_process else {
            return false;
        };
        let Some(process) = processes.iter().find(|process| process.pid == pid) else {
            return false;
        };
        self.confirm_kill = true;
        self.kill_pid = Some(pid);
        self.kill_start = process.start_time;
        true
    }

    pub fn cancel_kill(&mut self) {
        self.confirm_kill = false;
        self.kill_pid = None;
    }

    pub fn finish_kill(&mut self, result: Result<String, String>) {
        self.confirm_kill = false;
        self.kill_pid = None;

        match result {
            Ok(message) => {
                self.set_notice(message, false);
                self.close_detail();
            }
            Err(message) => self.set_notice(message, true),
        }
    }

    fn set_notice(&mut self, text: String, is_error: bool) {
        self.notice = Some(text);
        self.notice_is_error = is_error;
        self.notice_until = Some(Instant::now() + NOTICE_TTL);
    }

    pub fn record(&mut self, snapshot: &Snapshot) {
        push_capped(&mut self.cpu_history, snapshot.cpu.usage_percent);
        push_capped(&mut self.memory_history, snapshot.memory.percent);
    }

    /// Hide the notice once its time is up; key presses do not clear it.
    pub fn expire_notice(&mut self, now: Instant) {
        if self.notice_until.is_some_and(|until| now >= until) {
            self.notice = None;
            self.notice_until = None;
        }
    }

    /// Stop or resume automatic refreshes. Navigation, sorting and search keep
    /// working on the data that was collected last; the manual refresh key
    /// still samples once.
    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
    }
}

fn push_capped(history: &mut Vec<f32>, value: f32) {
    if history.len() == HISTORY_LEN {
        history.remove(0);
    }
    history.push(value);
}

/// Arrange sorted processes as a tree. Children follow their parent and keep
/// their sort order; a process whose parent is not in the list becomes a root.
fn tree_rows(sorted: Vec<&ProcessInfo>) -> Vec<(&ProcessInfo, usize)> {
    let visible = sorted
        .iter()
        .map(|process| process.pid)
        .collect::<HashSet<_>>();
    let mut children: HashMap<u32, Vec<&ProcessInfo>> = HashMap::new();
    let mut roots = Vec::new();
    for &process in &sorted {
        match process.parent {
            Some(parent) if parent != process.pid && visible.contains(&parent) => {
                children.entry(parent).or_default().push(process);
            }
            _ => roots.push(process),
        }
    }

    let mut rows = Vec::with_capacity(sorted.len());
    let mut seen = HashSet::new();
    let mut stack = roots
        .iter()
        .rev()
        .map(|process| (*process, 0))
        .collect::<Vec<_>>();
    while let Some((process, depth)) = stack.pop() {
        if !seen.insert(process.pid) {
            continue;
        }
        rows.push((process, depth));
        if let Some(kids) = children.get(&process.pid) {
            stack.extend(kids.iter().rev().map(|kid| (*kid, depth + 1)));
        }
    }

    // Processes in a parent cycle are unreachable from any root; keep them.
    rows.extend(
        sorted
            .into_iter()
            .filter(|process| !seen.contains(&process.pid))
            .map(|process| (process, 0)),
    );
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            schema_version: SCHEMA_VERSION,
            timestamp: 0,
            uptime_secs: 100,
            host: HostInfo {
                hostname: "testbox".to_string(),
                os: "TestOS".to_string(),
                kernel: "1".to_string(),
                arch: "x86_64".to_string(),
            },
            cpu: CpuInfo {
                brand: "CPU".to_string(),
                logical_cores: 4,
                physical_cores: Some(4),
                usage_percent: 10.0,
                per_core: vec![10.0; 4],
            },
            memory: MemoryInfo {
                total: 100,
                used: 50,
                available: 50,
                percent: 50.0,
            },
            swap: SwapInfo {
                total: 0,
                used: 0,
                percent: 0.0,
            },
            load: LoadInfo {
                one: 0.0,
                five: 0.0,
                fifteen: 0.0,
            },
            disks: vec![DiskInfo {
                name: "disk0".to_string(),
                file_system: "apfs".to_string(),
                mount_point: "/".to_string(),
                kind: "SSD".to_string(),
                removable: false,
                read_only: false,
                total: 100,
                used: 50,
                available: 50,
                read_total: 0,
                written_total: 0,
                percent: 50.0,
            }],
            networks: vec![
                NetworkInfo {
                    name: "en0".to_string(),
                    mac: "-".to_string(),
                    mtu: 1500,
                    addresses: vec![],
                    rx_total: 10,
                    tx_total: 10,
                    rx_per_sec: 1.0,
                    tx_per_sec: 1.0,
                    packets_rx: 1,
                    packets_tx: 1,
                    errors_rx: 0,
                    errors_tx: 0,
                },
                NetworkInfo {
                    name: "lo0".to_string(),
                    mac: "-".to_string(),
                    mtu: 1500,
                    addresses: vec![],
                    rx_total: 10,
                    tx_total: 10,
                    rx_per_sec: 1.0,
                    tx_per_sec: 1.0,
                    packets_rx: 1,
                    packets_tx: 1,
                    errors_rx: 0,
                    errors_tx: 0,
                },
            ],
            processes: ProcessSummary {
                total: 2,
                by_cpu: vec![],
                by_memory: vec![],
            },
        }
    }

    fn process(pid: u32, name: &str, cpu: f32, memory: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_string(),
            cpu_percent: cpu,
            memory,
            disk_read: 0,
            disk_written: 0,
            parent: None,
            user: String::new(),
            disk_read_per_sec: 0.0,
            disk_written_per_sec: 0.0,
            start_time: 0,
        }
    }

    fn processes(ids: &[u32]) -> Vec<ProcessInfo> {
        ids.iter()
            .map(|pid| process(*pid, &format!("proc-{pid}"), 0.0, 0))
            .collect()
    }

    #[test]
    fn cycles_tabs_in_both_directions() {
        let mut app = App::new();
        assert_eq!(app.tab, Tab::Overview);
        app.next_tab();
        assert_eq!(app.tab, Tab::Processes);
        app.prev_tab();
        assert_eq!(app.tab, Tab::Overview);
        app.prev_tab();
        assert_eq!(app.tab, Tab::Network);
    }

    #[test]
    fn keeps_selection_by_pid_across_resorts() {
        let snapshot = snapshot();
        let first = processes(&[10, 20, 30]);
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &first);
        app.move_selection(1, &snapshot, &first);
        assert_eq!(app.selected_process, Some(20));

        // The list is re-sorted; selection should follow the pid.
        let reordered = processes(&[30, 20, 10]);
        app.sync(&snapshot, &reordered);
        assert_eq!(app.selected_process, Some(20));
        assert_eq!(app.process_list.cursor, 1);
    }

    #[test]
    fn cursor_clamps_when_selected_process_disappears() {
        let snapshot = snapshot();
        let first = processes(&[10, 20]);
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &first);
        app.move_selection(1, &snapshot, &first);
        assert_eq!(app.selected_process, Some(20));

        let shorter = processes(&[10]);
        app.sync(&snapshot, &shorter);
        assert_eq!(app.selected_process, Some(10));
        assert_eq!(app.process_list.cursor, 0);
    }

    #[test]
    fn ignores_loopback_in_network_tab() {
        let snapshot = snapshot();
        let mut app = App::new();
        app.sync(&snapshot, &processes(&[10]));
        app.set_tab(Tab::Network);
        assert_eq!(app.selected_network.as_deref(), Some("en0"));

        app.move_selection(1, &snapshot, &processes(&[10]));
        assert_eq!(app.selected_network.as_deref(), Some("en0"));
    }

    #[test]
    fn opens_and_closes_details_only_outside_overview() {
        let snapshot = snapshot();
        let processes = processes(&[10]);
        let mut app = App::new();
        app.sync(&snapshot, &processes);

        assert!(!app.open_detail());
        app.set_tab(Tab::Processes);
        assert!(app.open_detail());
        assert!(app.detail);
        app.close_detail();
        assert!(!app.detail);
    }

    #[test]
    fn scroll_keeps_cursor_visible() {
        let mut list = ListState {
            cursor: 5,
            offset: 0,
        };
        list.scroll(3);
        assert_eq!(list.offset, 3);
        list.cursor = 2;
        list.scroll(3);
        assert_eq!(list.offset, 2);
    }

    #[test]
    fn filters_by_name_and_pid() {
        let list = vec![
            process(1, "Finder", 1.0, 10),
            process(2, "firefox", 2.0, 20),
            process(42, "node", 3.0, 30),
        ];
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot(), &list);

        app.start_search();
        for ch in "fin".chars() {
            app.push_search(ch, &list);
        }
        let visible = app.visible_processes(&list);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].pid, 1);

        app.cancel_search(&list);
        app.start_search();
        for ch in "42".chars() {
            app.push_search(ch, &list);
        }
        let visible = app.visible_processes(&list);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].pid, 42);
    }

    #[test]
    fn filtering_preserves_selection_when_still_visible() {
        let list = vec![process(1, "alpha", 1.0, 10), process(2, "beta", 2.0, 20)];
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot(), &list);
        // CPU sort puts "beta" first.
        assert_eq!(app.selected_process, Some(2));

        app.start_search();
        app.push_search('b', &list);
        assert_eq!(app.selected_process, Some(2));

        app.push_search('x', &list);
        assert_eq!(app.selected_process, None);
        app.backspace_search(&list);
        assert_eq!(app.selected_process, Some(2));
    }

    #[test]
    fn escape_during_search_restores_the_previous_filter() {
        let list = vec![process(1, "alpha", 1.0, 10), process(2, "beta", 2.0, 20)];
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot(), &list);

        app.start_search();
        app.push_search('a', &list);
        app.apply_search();
        assert_eq!(app.filter, "a");

        app.start_search();
        app.push_search('l', &list);
        app.cancel_search(&list);
        assert_eq!(app.filter, "a");
        assert!(!app.searching);
    }

    #[test]
    fn sorts_by_memory_and_name() {
        let list = vec![
            process(1, "beta", 50.0, 10),
            process(2, "alpha", 5.0, 100),
            process(3, "gamma", 5.0, 50),
        ];
        let mut app = App::new();

        app.sort = SortKey::Memory;
        app.descending = true;
        let order = app
            .sorted_processes(&list)
            .into_iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>();
        assert_eq!(order, [2, 3, 1]);

        app.sort = SortKey::Name;
        app.descending = false;
        let order = app
            .sorted_processes(&list)
            .into_iter()
            .map(|process| process.name.clone())
            .collect::<Vec<_>>();
        assert_eq!(order, ["alpha", "beta", "gamma"]);
    }

    #[test]
    fn equal_values_keep_a_stable_pid_order() {
        let list = vec![
            process(30, "c", 5.0, 10),
            process(10, "a", 5.0, 10),
            process(20, "b", 5.0, 10),
        ];
        let mut app = App::new();
        app.sort = SortKey::Cpu;
        app.descending = true;
        let order = app
            .sorted_processes(&list)
            .into_iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>();
        assert_eq!(order, [10, 20, 30]);
    }

    #[test]
    fn sorts_by_disk_io() {
        let list = vec![
            ProcessInfo {
                pid: 1,
                name: "one".to_string(),
                cpu_percent: 0.0,
                memory: 0,
                disk_read: 30,
                disk_written: 5,
                parent: None,
                user: String::new(),
                disk_read_per_sec: 30.0,
                disk_written_per_sec: 5.0,
                start_time: 0,
            },
            ProcessInfo {
                pid: 2,
                name: "two".to_string(),
                cpu_percent: 0.0,
                memory: 0,
                disk_read: 10,
                disk_written: 50,
                parent: None,
                user: String::new(),
                disk_read_per_sec: 10.0,
                disk_written_per_sec: 50.0,
                start_time: 0,
            },
            ProcessInfo {
                pid: 3,
                name: "three".to_string(),
                cpu_percent: 0.0,
                memory: 0,
                disk_read: 20,
                disk_written: 20,
                parent: None,
                user: String::new(),
                disk_read_per_sec: 20.0,
                disk_written_per_sec: 20.0,
                start_time: 0,
            },
        ];
        let mut app = App::new();

        app.sort = SortKey::DiskRead;
        app.descending = true;
        let order = app
            .sorted_processes(&list)
            .into_iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>();
        assert_eq!(order, [1, 3, 2]);

        app.sort = SortKey::DiskWrite;
        let order = app
            .sorted_processes(&list)
            .into_iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>();
        assert_eq!(order, [2, 3, 1]);
    }

    #[test]
    fn cycling_sort_keeps_selection() {
        let list = vec![
            process(1, "one", 1.0, 30),
            process(2, "two", 9.0, 20),
            process(3, "three", 5.0, 10),
        ];
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot(), &list);
        assert_eq!(app.selected_process, Some(2));

        app.cycle_sort(&list);
        assert_eq!(app.sort, SortKey::Memory);
        assert!(app.descending);
        assert_eq!(app.selected_process, Some(2));
    }

    #[test]
    fn tree_view_is_on_by_default() {
        let app = App::new();
        assert!(app.tree);
    }

    #[test]
    fn tree_view_nests_children_under_parents() {
        let mut list = vec![
            process(1, "init", 0.0, 0),
            process(2, "sh", 0.0, 0),
            process(3, "vim", 0.0, 0),
            process(4, "daemon", 0.0, 0),
        ];
        list[1].parent = Some(1);
        list[2].parent = Some(2);
        list[3].parent = Some(1);
        let mut app = App::new();
        app.sort = SortKey::Pid;
        app.descending = false;
        app.tree = true;

        let rows = app
            .visible_rows(&list)
            .into_iter()
            .map(|(process, depth)| (process.pid, depth))
            .collect::<Vec<_>>();
        assert_eq!(rows, [(1, 0), (2, 1), (3, 2), (4, 1)]);
    }

    #[test]
    fn tree_view_keeps_processes_in_a_parent_cycle() {
        let mut list = vec![process(10, "a", 0.0, 0), process(11, "b", 0.0, 0)];
        list[0].parent = Some(11);
        list[1].parent = Some(10);
        let mut app = App::new();
        app.tree = true;

        assert_eq!(app.visible_rows(&list).len(), 2);
    }

    #[test]
    fn mine_filter_keeps_only_the_current_user() {
        let mut list = vec![process(1, "a", 0.0, 0), process(2, "b", 0.0, 0)];
        list[0].user = "alice".to_string();
        list[1].user = "root".to_string();
        let mut app = App::new();
        app.current_user = "alice".to_string();
        assert_eq!(app.visible_processes(&list).len(), 2);

        app.toggle_mine(&list);
        let pids = app
            .visible_processes(&list)
            .into_iter()
            .map(|process| process.pid)
            .collect::<Vec<_>>();
        assert_eq!(pids, [1]);
    }

    #[test]
    fn kill_works_from_the_list_and_the_detail() {
        let snapshot = snapshot();
        let processes = processes(&[10]);
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);

        assert!(app.request_kill(&processes));
        assert!(app.confirm_kill);
        assert_eq!(app.kill_pid, Some(10));
        app.cancel_kill();
        assert!(!app.confirm_kill);

        assert!(app.open_detail());
        assert!(app.request_kill(&processes));
        assert_eq!(app.kill_pid, Some(10));
    }

    #[test]
    fn kill_needs_a_selected_process_on_the_processes_tab() {
        let snapshot = snapshot();
        let processes = processes(&[10]);
        let mut app = App::new();
        app.sync(&snapshot, &processes);
        assert!(!app.request_kill(&processes));

        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &[]);
        assert!(!app.request_kill(&processes));
    }

    #[test]
    fn detail_closes_when_its_process_exits() {
        let snapshot = snapshot();
        let first = processes(&[10, 20]);
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &first);
        app.move_selection(1, &snapshot, &first);
        assert!(app.open_detail());

        let shorter = processes(&[10]);
        app.sync(&snapshot, &shorter);
        assert!(!app.detail);
        assert_eq!(app.notice.as_deref(), Some("process 20 exited"));
    }

    #[test]
    fn successful_kill_closes_detail() {
        let snapshot = snapshot();
        let processes = processes(&[10]);
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        assert!(app.open_detail());
        assert!(app.request_kill(&processes));

        app.finish_kill(Ok("asked 10 to stop".to_string()));
        assert!(!app.detail);
        assert!(!app.confirm_kill);
        assert_eq!(app.notice.as_deref(), Some("asked 10 to stop"));
        assert!(!app.notice_is_error);
    }

    #[test]
    fn history_keeps_only_recent_samples() {
        let snapshot = snapshot();
        let mut app = App::new();
        for _ in 0..HISTORY_LEN + 5 {
            app.record(&snapshot);
        }
        assert_eq!(app.cpu_history.len(), HISTORY_LEN);
        assert_eq!(app.memory_history.len(), HISTORY_LEN);
    }

    #[test]
    fn notices_expire_after_a_few_seconds() {
        let mut app = App::new();
        app.set_notice("asked 10 to stop".to_string(), false);

        app.expire_notice(Instant::now());
        assert_eq!(app.notice.as_deref(), Some("asked 10 to stop"));

        app.expire_notice(Instant::now() + Duration::from_secs(10));
        assert!(app.notice.is_none());
    }

    #[test]
    fn pause_toggles_without_touching_selection() {
        let snapshot = snapshot();
        let processes = processes(&[10, 20, 30]);
        let mut app = App::new();
        app.set_tab(Tab::Processes);
        app.sync(&snapshot, &processes);
        app.move_selection(1, &snapshot, &processes);
        let selected = app.selected_process;

        assert!(!app.paused);
        app.toggle_pause();
        assert!(app.paused);
        assert_eq!(app.tab, Tab::Processes);
        assert_eq!(app.selected_process, selected);

        app.toggle_pause();
        assert!(!app.paused);
    }
}
