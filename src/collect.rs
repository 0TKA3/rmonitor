use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysinfo::{Disks, MINIMUM_CPU_UPDATE_INTERVAL, Networks, ProcessesToUpdate, System};

/// A complete point-in-time view of the machine.
#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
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
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub percent: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetworkInfo {
    pub name: String,
    pub rx_total: u64,
    pub tx_total: u64,
    pub rx_per_sec: f64,
    pub tx_per_sec: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessSummary {
    pub total: usize,
    pub by_cpu: Vec<ProcessInfo>,
    pub by_memory: Vec<ProcessInfo>,
}

/// Collects system samples, keeping the small amount of state needed to
/// compute rates (network traffic) and CPU usage deltas.
pub struct Collector {
    sys: System,
    disks: Disks,
    networks: Networks,
    net_baseline: HashMap<String, (u64, u64)>,
    net_baseline_at: Instant,
    host: HostInfo,
    top: usize,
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
        let mut sys = System::new_all();
        std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        sys.refresh_cpu_usage();
        sys.refresh_processes(ProcessesToUpdate::All, true);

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
            networks,
            net_baseline,
            net_baseline_at,
            host,
            top: top.max(1),
        }
    }

    pub fn snapshot(&mut self) -> Snapshot {
        self.sys.refresh_memory();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        self.disks.refresh(true);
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
                rx_total: rx,
                tx_total: tx,
                rx_per_sec: rx.saturating_sub(prev_rx) as f64 / elapsed,
                tx_per_sec: tx.saturating_sub(prev_tx) as f64 / elapsed,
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

        let mut processes = Vec::with_capacity(self.sys.processes().len());
        for (pid, process) in self.sys.processes() {
            let mut name = process.name().to_string_lossy().trim().to_string();
            if name.is_empty() {
                name = process
                    .exe()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("pid {}", pid.as_u32()));
            }
            processes.push(ProcessInfo {
                pid: pid.as_u32(),
                name,
                cpu_percent: process.cpu_usage(),
                memory: process.memory(),
            });
        }
        let process_count = processes.len();

        let mut by_cpu = processes.clone();
        by_cpu.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
        by_cpu.truncate(self.top);

        processes.sort_by(|a, b| b.memory.cmp(&a.memory));
        processes.truncate(self.top);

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
                DiskInfo {
                    name: disk.name().to_string_lossy().into_owned(),
                    file_system: disk.file_system().to_string_lossy().into_owned(),
                    mount_point: disk.mount_point().to_string_lossy().into_owned(),
                    total,
                    used,
                    available,
                    percent: percent(used, total),
                }
            })
            .collect::<Vec<_>>();
        disks.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));

        Snapshot {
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
                by_memory: processes,
            },
        }
    }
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
