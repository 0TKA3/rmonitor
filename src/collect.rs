use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{
    Disks, MINIMUM_CPU_UPDATE_INTERVAL, Networks, Pid, ProcessesToUpdate, System, Users,
};

use crate::format;

/// Version of the JSON layout; bumped when a field is renamed or removed.
pub const SCHEMA_VERSION: u32 = 1;

/// A complete point-in-time view of the machine.
#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub schema_version: u32,
    /// Unix timestamp of the sample.
    pub timestamp: u64,
    pub uptime_secs: u64,
    pub host: HostInfo,
    pub cpu: CpuInfo,
    pub memory: MemoryInfo,
    pub swap: SwapInfo,
    pub load: LoadInfo,
    pub disks: Vec<DiskInfo>,
    pub networks: Vec<NetworkInfo>,
    pub processes: ProcessSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostInfo {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub arch: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CpuInfo {
    pub brand: String,
    pub logical_cores: usize,
    pub physical_cores: Option<usize>,
    pub usage_percent: f32,
    pub per_core: Vec<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryInfo {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub percent: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwapInfo {
    pub total: u64,
    pub used: u64,
    pub percent: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadInfo {
    pub one: f64,
    pub five: f64,
    pub fifteen: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskInfo {
    pub name: String,
    pub file_system: String,
    pub mount_point: String,
    pub kind: String,
    pub removable: bool,
    pub read_only: bool,
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub read_total: u64,
    pub written_total: u64,
    pub percent: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetworkInfo {
    pub name: String,
    pub mac: String,
    pub mtu: u64,
    pub addresses: Vec<String>,
    pub rx_total: u64,
    pub tx_total: u64,
    pub rx_per_sec: f64,
    pub tx_per_sec: f64,
    pub packets_rx: u64,
    pub packets_tx: u64,
    pub errors_rx: u64,
    pub errors_tx: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory: u64,
    pub disk_read: u64,
    pub disk_written: u64,
    pub disk_read_per_sec: f64,
    pub disk_written_per_sec: f64,
    pub parent: Option<u32>,
    pub user: String,
    /// Unix time the process started; tells a reused PID apart from the original.
    #[serde(skip)]
    pub start_time: u64,
}

/// Extra information shown on the process detail screen.
#[derive(Debug, Clone, Serialize)]
pub struct ProcessDetail {
    pub pid: u32,
    pub name: String,
    pub status: String,
    pub cpu_percent: f32,
    pub memory: u64,
    pub virtual_memory: u64,
    pub parent: Option<u32>,
    pub run_time_secs: u64,
    pub exe: Option<String>,
    pub command: String,
    pub disk_read_bytes: u64,
    pub disk_written_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessSummary {
    pub total: usize,
    pub by_cpu: Vec<ProcessInfo>,
    pub by_memory: Vec<ProcessInfo>,
}

// Disk usage and the mount list change slowly, while a refresh costs ~24 ms
// on macOS (CoreFoundation resource lookups). Sample them on their own slower
// cadence instead of on every snapshot.
const DISK_REFRESH_INTERVAL: Duration = Duration::from_secs(5);

/// Collects system samples, keeping the small amount of state needed to
/// compute rates (network traffic) and CPU usage deltas.
pub struct Collector {
    sys: System,
    disks: Disks,
    disks_refreshed_at: Instant,
    networks: Networks,
    net_baseline: HashMap<String, (u64, u64)>,
    net_baseline_at: Instant,
    process_io: HashMap<u32, (u64, u64)>,
    process_io_at: Instant,
    users: Users,
    host: HostInfo,
    top: usize,
    processes: Vec<ProcessInfo>,
}

impl Collector {
    pub fn new(top: usize) -> Self {
        // Take the network baseline before the CPU priming sleep so the first
        // snapshot reports a meaningful rate instead of a near-zero interval.
        let networks = Networks::new_with_refreshed_list();
        let net_baseline = network_totals(&networks);
        let net_baseline_at = Instant::now();

        // CPU and per-process usage are computed from deltas, so the first
        // sample needs to be followed by a second one after a short delay.
        // `new_all` provides that first sample; the first `snapshot` call is
        // the second one, taken once the priming delay has elapsed.
        let process_io_at = Instant::now();
        let sys = System::new_all();
        let process_io = sys
            .processes()
            .iter()
            .map(|(pid, process)| {
                let disk = process.disk_usage();
                (
                    pid.as_u32(),
                    (disk.total_read_bytes, disk.total_written_bytes),
                )
            })
            .collect();
        std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);

        let host = HostInfo {
            hostname: System::host_name()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "localhost".to_string()),
            os: System::long_os_version()
                .or_else(System::name)
                .unwrap_or_else(|| "unknown OS".to_string()),
            kernel: System::kernel_version().unwrap_or_default(),
            arch: System::cpu_arch(),
        };

        Self {
            sys,
            disks: Disks::new_with_refreshed_list(),
            disks_refreshed_at: Instant::now(),
            networks,
            net_baseline,
            net_baseline_at,
            process_io,
            process_io_at,
            users: Users::new_with_refreshed_list(),
            host,
            top: top.max(1),
            processes: Vec::new(),
        }
    }

    pub fn snapshot(&mut self) -> Snapshot {
        self.take_snapshot(false)
    }

    pub fn snapshot_forced_disks(&mut self) -> Snapshot {
        self.take_snapshot(true)
    }

    fn take_snapshot(&mut self, force_disks: bool) -> Snapshot {
        self.sys.refresh_memory();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        if force_disks || self.disks_refreshed_at.elapsed() >= DISK_REFRESH_INTERVAL {
            self.disks.refresh(true);
            self.disks_refreshed_at = Instant::now();
        }
        self.networks.refresh(true);

        let now = Instant::now();
        let elapsed = now
            .duration_since(self.net_baseline_at)
            .as_secs_f64()
            .max(0.001);

        let mut networks = Vec::with_capacity(self.networks.list().len());
        for (name, data) in self.networks.list() {
            let rx = data.total_received();
            let tx = data.total_transmitted();
            let (prev_rx, prev_tx) = self.net_baseline.get(name).copied().unwrap_or((rx, tx));

            networks.push(NetworkInfo {
                name: name.clone(),
                mac: if data.mac_address().is_unspecified() {
                    "-".to_string()
                } else {
                    data.mac_address().to_string()
                },
                mtu: data.mtu(),
                addresses: data
                    .ip_networks()
                    .iter()
                    .map(|network| network.to_string())
                    .collect(),
                rx_total: rx,
                tx_total: tx,
                rx_per_sec: rx.saturating_sub(prev_rx) as f64 / elapsed,
                tx_per_sec: tx.saturating_sub(prev_tx) as f64 / elapsed,
                packets_rx: data.total_packets_received(),
                packets_tx: data.total_packets_transmitted(),
                errors_rx: data.total_errors_on_received(),
                errors_tx: data.total_errors_on_transmitted(),
            });
        }
        self.net_baseline = network_totals(&self.networks);
        self.net_baseline_at = now;

        networks.retain(|network| network.rx_total > 0 || network.tx_total > 0);
        networks.sort_by(|a, b| (b.rx_total + b.tx_total).cmp(&(a.rx_total + a.tx_total)));

        let total_memory = self.sys.total_memory();
        let used_memory = self.sys.used_memory();
        let total_swap = self.sys.total_swap();
        let used_swap = self.sys.used_swap();

        let cpus = self.sys.cpus();
        let per_core = cpus.iter().map(|cpu| cpu.cpu_usage()).collect::<Vec<_>>();
        let logical_cores = per_core.len().max(1);
        let brand = cpus
            .first()
            .map(|cpu| cpu.brand().trim().to_string())
            .filter(|brand| !brand.is_empty())
            .unwrap_or_else(|| "unknown CPU".to_string());

        let io_now = Instant::now();
        let io_elapsed = io_now
            .duration_since(self.process_io_at)
            .as_secs_f64()
            .max(0.001);
        let mut process_io = HashMap::with_capacity(self.sys.processes().len());
        let mut processes = Vec::with_capacity(self.sys.processes().len());
        for (pid, process) in self.sys.processes() {
            let pid = pid.as_u32();
            let disk = process.disk_usage();
            let (prev_read, prev_written) = self
                .process_io
                .get(&pid)
                .copied()
                .unwrap_or((disk.total_read_bytes, disk.total_written_bytes));
            process_io.insert(pid, (disk.total_read_bytes, disk.total_written_bytes));
            processes.push(ProcessInfo {
                pid,
                name: process_display_name(process, pid),
                cpu_percent: process.cpu_usage(),
                memory: process.memory(),
                disk_read: disk.total_read_bytes,
                disk_written: disk.total_written_bytes,
                disk_read_per_sec: disk.total_read_bytes.saturating_sub(prev_read) as f64
                    / io_elapsed,
                disk_written_per_sec: disk.total_written_bytes.saturating_sub(prev_written) as f64
                    / io_elapsed,
                parent: process.parent().map(|parent| parent.as_u32()),
                user: process
                    .user_id()
                    .and_then(|uid| self.users.get_user_by_id(uid))
                    .map_or_else(String::new, |user| user.name().to_string()),
                start_time: process.start_time(),
            });
        }
        self.process_io = process_io;
        self.process_io_at = io_now;
        let process_count = processes.len();

        processes.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| a.pid.cmp(&b.pid))
        });
        let by_cpu = processes.iter().take(self.top).cloned().collect();

        let mut ranked = processes.iter().collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.memory.cmp(&a.memory).then_with(|| a.pid.cmp(&b.pid)));
        let by_memory = ranked.into_iter().take(self.top).cloned().collect();

        self.processes = processes;

        let load = System::load_average();

        let mut disks = self
            .disks
            .list()
            .iter()
            .filter(|disk| monitorable_disk(disk))
            .map(|disk| {
                let total = disk.total_space();
                let available = disk.available_space();
                let used = total.saturating_sub(available);
                let usage = disk.usage();
                DiskInfo {
                    name: format::sanitize(&disk.name().to_string_lossy()),
                    file_system: format::sanitize(&disk.file_system().to_string_lossy()),
                    mount_point: format::sanitize(&disk.mount_point().to_string_lossy()),
                    kind: disk.kind().to_string(),
                    removable: disk.is_removable(),
                    read_only: disk.is_read_only(),
                    total,
                    used,
                    available,
                    read_total: usage.total_read_bytes,
                    written_total: usage.total_written_bytes,
                    percent: percent(used, total),
                }
            })
            .collect::<Vec<_>>();
        disks.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));

        Snapshot {
            schema_version: SCHEMA_VERSION,
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0),
            uptime_secs: System::uptime(),
            host: self.host.clone(),
            cpu: CpuInfo {
                brand,
                logical_cores,
                physical_cores: System::physical_core_count(),
                usage_percent: self.sys.global_cpu_usage(),
                per_core,
            },
            memory: MemoryInfo {
                total: total_memory,
                used: used_memory,
                available: self.sys.available_memory(),
                percent: percent(used_memory, total_memory),
            },
            swap: SwapInfo {
                total: total_swap,
                used: used_swap,
                percent: percent(used_swap, total_swap),
            },
            load: LoadInfo {
                one: load.one,
                five: load.five,
                fifteen: load.fifteen,
            },
            disks,
            networks,
            processes: ProcessSummary {
                total: process_count,
                by_cpu,
                by_memory,
            },
        }
    }

    /// The full process list from the latest snapshot, sorted by CPU usage.
    pub fn processes(&self) -> &[ProcessInfo] {
        &self.processes
    }

    /// The user that owns this rmonitor process, as shown in the process list.
    pub fn current_user(&self) -> String {
        self.sys
            .process(Pid::from_u32(std::process::id()))
            .and_then(|process| process.user_id())
            .and_then(|uid| self.users.get_user_by_id(uid))
            .map_or_else(String::new, |user| user.name().to_string())
    }

    /// Collect extra fields for the process detail screen.
    pub fn process_detail(&self, pid: u32) -> Option<ProcessDetail> {
        let process = self.sys.process(Pid::from_u32(pid))?;
        let command = format::sanitize(
            &process
                .cmd()
                .iter()
                .map(|part| part.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
        );
        let exe = process
            .exe()
            .map(|path| format::sanitize(&path.to_string_lossy()));

        Some(ProcessDetail {
            pid,
            name: process_display_name(process, pid),
            status: process.status().to_string(),
            cpu_percent: process.cpu_usage(),
            memory: process.memory(),
            virtual_memory: process.virtual_memory(),
            parent: process.parent().map(|parent| parent.as_u32()),
            run_time_secs: process.run_time(),
            command: if command.is_empty() {
                exe.clone().unwrap_or_default()
            } else {
                command
            },
            exe,
            disk_read_bytes: process.disk_usage().total_read_bytes,
            disk_written_bytes: process.disk_usage().total_written_bytes,
        })
    }

    /// Ask a process to stop gracefully (SIGTERM) or force it (SIGKILL on Unix).
    ///
    /// `start_time` is the start time the user saw in the list. The process is
    /// re-read first, so a PID that was reused since then is never signalled.
    pub fn kill_process(
        &mut self,
        pid: u32,
        start_time: u64,
        force: bool,
    ) -> Result<String, String> {
        if pid <= 1 {
            return Err(format!("refusing to signal pid {pid}"));
        }

        self.sys
            .refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
        let process = self
            .sys
            .process(Pid::from_u32(pid))
            .ok_or_else(|| format!("process {pid} no longer exists"))?;
        if process.start_time() != start_time {
            return Err(format!("process {pid} was replaced; refresh and try again"));
        }

        #[cfg(unix)]
        {
            let signal = if force {
                sysinfo::Signal::Kill
            } else {
                sysinfo::Signal::Term
            };
            match process.kill_with(signal) {
                Some(true) => Ok(if force {
                    format!("force-killed {pid}")
                } else {
                    format!("asked {pid} to stop")
                }),
                Some(false) => Err(format!("could not signal {pid} (permission denied?)")),
                None => Err(format!("process {pid} no longer exists")),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = force;
            if process.kill() {
                Ok(format!("process {pid} terminated"))
            } else {
                Err(format!("could not terminate {pid}"))
            }
        }
    }
}

fn process_display_name(process: &sysinfo::Process, pid: u32) -> String {
    let name = format::sanitize(process.name().to_string_lossy().trim());
    if !name.is_empty() {
        return name;
    }
    process
        .exe()
        .and_then(|path| path.file_name())
        .map(|name| format::sanitize(&name.to_string_lossy()))
        .unwrap_or_else(|| format!("pid {pid}"))
}

fn network_totals(networks: &Networks) -> HashMap<String, (u64, u64)> {
    networks
        .list()
        .iter()
        .map(|(name, data)| {
            (
                name.clone(),
                (data.total_received(), data.total_transmitted()),
            )
        })
        .collect()
}

fn percent(used: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64 * 100.0) as f32
    }
}

pub fn is_noise_interface(name: &str) -> bool {
    matches!(name, "lo" | "lo0") || name.starts_with("awdl") || name.starts_with("llw")
}

/// Interfaces for the network tab: no loopback or Apple peer-to-peer
/// interfaces, sorted by name so the list stays stable while navigating.
pub fn tab_networks(snapshot: &Snapshot) -> Vec<&NetworkInfo> {
    let mut networks = snapshot
        .networks
        .iter()
        .filter(|network| !is_noise_interface(&network.name))
        .collect::<Vec<_>>();
    networks.sort_by(|a, b| a.name.cmp(&b.name));
    networks
}

/// Interfaces for the compact overview: drop idle ones as well.
pub fn overview_networks(snapshot: &Snapshot) -> Vec<&NetworkInfo> {
    snapshot
        .networks
        .iter()
        .filter(|network| !is_noise_interface(&network.name))
        .filter(|network| {
            network.rx_per_sec + network.tx_per_sec >= 1.0
                || network.rx_total + network.tx_total >= 1024 * 1024
        })
        .collect()
}

/// Hide pseudo filesystems that are not useful to monitor.
fn monitorable_disk(disk: &sysinfo::Disk) -> bool {
    if disk.total_space() == 0 {
        return false;
    }

    let mount = disk.mount_point().to_string_lossy();
    if mount.starts_with("/System/Volumes/") || mount == "/private/var/vm" {
        return false;
    }

    let file_system = disk.file_system().to_string_lossy().to_ascii_lowercase();
    !matches!(
        file_system.as_str(),
        "devfs"
            | "autofs"
            | "map"
            | "squashfs"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "tracefs"
            | "debugfs"
            | "securityfs"
            | "pstore"
            | "bpf"
            | "configfs"
            | "fusectl"
            | "mqueue"
            | "hugetlbfs"
            | "devpts"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn reads_own_process_details() {
        let mut collector = Collector::new(3);
        let _ = collector.snapshot();

        let detail = collector
            .process_detail(std::process::id())
            .expect("current process should be visible");

        assert_eq!(detail.pid, std::process::id());
        assert!(!detail.name.is_empty());
        assert!(!detail.status.is_empty());
    }

    #[test]
    fn keeps_full_process_list_sorted_by_cpu() {
        let mut collector = Collector::new(2);
        let snapshot = collector.snapshot();

        assert!(collector.processes().len() >= snapshot.processes.by_cpu.len());
        assert!(snapshot.processes.by_cpu.len() <= 2);

        let listed = collector.processes();
        for pair in listed.windows(2) {
            assert!(pair[0].cpu_percent >= pair[1].cpu_percent);
        }
    }

    #[test]
    fn knows_the_owner_of_this_process() {
        let mut collector = Collector::new(1);
        let _ = collector.snapshot();
        let own = collector
            .processes()
            .iter()
            .find(|process| process.pid == std::process::id())
            .expect("own process is listed");

        assert!(!collector.current_user().is_empty());
        assert_eq!(own.user, collector.current_user());
    }

    #[test]
    fn refuses_dangerous_kills() {
        let mut collector = Collector::new(1);
        assert!(collector.kill_process(0, 0, false).is_err());
        assert!(collector.kill_process(1, 0, false).is_err());
        assert!(collector.kill_process(999_999_999, 0, false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_signal_a_replaced_pid() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let mut collector = Collector::new(1);
        let _ = collector.snapshot();
        let start = collector
            .processes()
            .iter()
            .find(|process| process.pid == child.id())
            .expect("child is listed")
            .start_time;

        let result = collector.kill_process(child.id(), start + 1, false);
        let still_running = child.try_wait().expect("poll child").is_none();
        let _ = child.kill();
        let _ = child.wait();

        assert!(result.unwrap_err().contains("was replaced"));
        assert!(still_running);
    }

    #[cfg(unix)]
    #[test]
    fn terminates_a_child_process() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let mut collector = Collector::new(1);
        let _ = collector.snapshot();
        let start = collector
            .processes()
            .iter()
            .find(|process| process.pid == child.id())
            .expect("child is listed")
            .start_time;

        let message = collector
            .kill_process(child.id(), start, false)
            .expect("signal child");
        assert!(message.contains("asked"), "{message}");

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().expect("wait for child").is_some() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                panic!("child did not exit after being asked to stop");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
