use crate::{gpu, hw, perf, net, res::ResCache, startup, store, sys};
use std::{
    collections::{HashMap, VecDeque},
    time::Instant,
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub const CAP: usize = 60;
pub const CRITICAL: [&str; 8] = ["system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe"];

#[derive(Clone)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
    pub exe: Option<String>,
    pub cpu: f32,
    pub mem: u64,
    pub disk: f64,
    pub net: f64,
    pub gpu: f32,
    pub title: Option<String>,
    pub user: String,
}

#[derive(Clone, Default)]
pub struct Series {
    pub cpu: VecDeque<f32>,
    pub mem: VecDeque<f32>,
}

pub fn push(q: &mut VecDeque<f32>, v: f32) {
    if q.len() == CAP {
        q.pop_front();
    }
    q.push_back(v);
}

#[derive(Clone, Default)]
pub struct GpuSeries {
    pub g3d: VecDeque<f32>,
    pub genc: VecDeque<f32>,
    pub gdec: VecDeque<f32>,
    pub ded: VecDeque<f32>,
}

#[derive(Clone)]
pub struct GpuState {
    pub adapter: gpu::Adapter,
    pub reg: hw::GpuReg,
    pub util: f32,
    pub ded_used: u64,
    pub shr_used: u64,
    pub temp: Option<f32>,
    pub series: GpuSeries,
}

#[derive(Clone)]
pub struct DiskState {
    pub number: u32,
    pub letters: String,
    pub info: hw::DiskInfo,
    pub formatted: u64,
    pub active: f32,
    pub rd: f64,
    pub wr: f64,
    pub ms: f32,
    pub s_active: VecDeque<f32>,
    pub s_rd: VecDeque<f32>,
    pub s_wr: VecDeque<f32>,
}

#[derive(Clone)]
pub struct NicState {
    pub name: String,
    pub rx: f64,
    pub tx: f64,
    pub bw: f64,
    pub s_rx: VecDeque<f32>,
    pub s_tx: VecDeque<f32>,
}

pub struct DataSnap {
    pub procs: Vec<Proc>,
    pub svc_pids: HashMap<u32, Vec<String>>,
    pub series: Series,
    pub sample: perf::Sample,
    pub sysinfo: perf::SysInfo,
    pub meminfo: perf::MemInfo,
    pub total_mem: u64,
    pub used_mem: u64,
    pub cpu_total: f32,
    pub mem_pct: f32,
    pub etw_active: bool,
    pub ticks: u32,
    pub gpus: Vec<GpuState>,
    pub disks: Vec<DiskState>,
    pub nics: Vec<NicState>,
    pub cur_pids: std::collections::HashSet<u32>,
}

pub struct Data {
    pub sys: Option<System>,
    pub procs: Vec<Proc>,
    cur: HashMap<u32, f32>,
    titles: HashMap<u32, String>,
    pub svc_pids: HashMap<u32, Vec<String>>,
    pub startup: Vec<startup::Item>,
    pub series: Series,
    pub cfg: store::Settings,
    pub net: HashMap<u32, f64>,
    pub etw: Option<net::Session>,
    pub etw_active: bool,
    pub perf: Option<perf::Perf>,
    pub sample: perf::Sample,
    pub sysinfo: perf::SysInfo,
    pub meminfo: perf::MemInfo,
    pub total_mem: u64,
    pub used_mem: u64,
    pub res: ResCache,
    pub cpu_total: f32,
    pub mem_pct: f32,
    pub ticks: u32,
    prev: Instant,
    pub is_admin: bool,
    pub efficiency: std::collections::HashSet<u32>,
    pub suspended: std::collections::HashSet<u32>,
    pub hw_mem: hw::MemHw,
    pub gpus: Vec<GpuState>,
    pub disks: Vec<DiskState>,
    pub nics: Vec<NicState>,
    nvml: Option<hw::Nvml>,
    nvml_tried: bool,
    user_cache: HashMap<u32, String>,
    pub want_gpu_temp: bool,
}

pub fn group_key(name: &str) -> String {
    name.to_lowercase()
}

impl Data {
    pub fn new(cfg: store::Settings) -> Data {
        let is_admin = sys::is_admin();
        let mut d = Data::new_inner(cfg, is_admin, true);
        d.gpus = gpu::adapters()
            .into_iter()
            .map(|a| GpuState { reg: hw::gpu_registry(&a.name), adapter: a, util: 0.0, ded_used: 0, shr_used: 0, temp: None, series: GpuSeries::default() })
            .collect();
        d
    }

    pub fn new_ui(cfg: store::Settings) -> Data {
        let is_admin = sys::is_admin();
        Data::new_inner(cfg, is_admin, false)
    }

    fn new_inner(cfg: store::Settings, is_admin: bool, with_collectors: bool) -> Data {
        let sys = if with_collectors {
            match System::new() {
                Ok(s) => Some(s),
                Err(_) => {
                    sys::start_real_taskmgr("", true);
                    std::process::exit(1);
                }
            }
        } else {
            None
        };
        let etw = if with_collectors && is_admin && cfg.etw { net::start() } else { None };
        let etw_active = etw.is_some();
        let perf = if with_collectors { perf::Perf::new() } else { None };
        let mut sysinfo = if with_collectors { perf::static_info() } else { Default::default() };
        let (total_mem, used_mem) = if let Some(s) = &sys {
            sysinfo.cpu_brand = s.cpus().first().map_or(String::new(), |c| c.brand().to_string());
            sysinfo.logical_cpus = s.cpus().len();
            (s.total_memory(), s.used_memory())
        } else {
            (0, 0)
        };
        Data {
            sys,
            procs: vec![],
            cur: HashMap::new(),
            titles: HashMap::new(),
            svc_pids: HashMap::new(),
            startup: vec![],
            series: Series::default(),
            etw,
            etw_active,
            cfg,
            net: HashMap::new(),
            perf,
            sample: perf::Sample::default(),
            sysinfo,
            meminfo: perf::MemInfo::default(),
            total_mem,
            used_mem,
            res: if with_collectors { ResCache::empty() } else { ResCache::new() },
            cpu_total: 0.0,
            mem_pct: 0.0,
            ticks: 0,
            prev: Instant::now(),
            is_admin,
            efficiency: Default::default(),
            suspended: Default::default(),
            hw_mem: if with_collectors { hw::memory_hw() } else { hw::MemHw::default() },
            gpus: vec![],
            disks: vec![],
            nics: vec![],
            nvml: None,
            nvml_tried: false,
            user_cache: HashMap::new(),
            want_gpu_temp: false,
        }
    }

    pub fn sync_etw(&mut self, want_etw: bool) -> bool {
        if !self.is_admin {
            self.etw_active = false;
            return false;
        }
        if want_etw && self.etw.is_none() {
            self.etw = net::start();
        } else if !want_etw {
            if let Some(s) = self.etw.take() {
                net::stop(s);
            }
            self.net.clear();
        }
        self.etw_active = self.etw.is_some();
        self.cfg.etw = self.etw_active;
        self.etw_active
    }

    pub fn snapshot(&self) -> DataSnap {
        DataSnap {
            procs: self.procs.clone(),
            svc_pids: self.svc_pids.clone(),
            series: self.series.clone(),
            sample: self.sample.clone(),
            sysinfo: self.sysinfo.clone(),
            meminfo: self.meminfo,
            total_mem: self.total_mem,
            used_mem: self.used_mem,
            cpu_total: self.cpu_total,
            mem_pct: self.mem_pct,
            etw_active: self.etw_active,
            ticks: self.ticks,
            gpus: self.gpus.clone(),
            disks: self.disks.clone(),
            nics: self.nics.clone(),
            cur_pids: self.cur.keys().copied().collect(),
        }
    }

    pub fn apply_snap(&mut self, s: DataSnap) {
        self.procs = s.procs;
        self.svc_pids = s.svc_pids;
        self.series = s.series;
        self.sample = s.sample;
        self.sysinfo = s.sysinfo;
        self.meminfo = s.meminfo;
        self.total_mem = s.total_mem;
        self.used_mem = s.used_mem;
        self.cpu_total = s.cpu_total;
        self.mem_pct = s.mem_pct;
        self.etw_active = s.etw_active;
        self.ticks = s.ticks;
        self.gpus = s.gpus;
        self.disks = s.disks;
        self.nics = s.nics;
        self.efficiency.retain(|p| s.cur_pids.contains(p));
        self.suspended.retain(|p| s.cur_pids.contains(p));
    }

    pub fn refresh(&mut self) {
        let Some(sys) = self.sys.as_mut() else { return };
        let dt = self.prev.elapsed().as_secs_f64().clamp(0.3, 5.0);
        self.prev = Instant::now();
        self.ticks += 1;
        let first = self.ticks == 1;
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let kind = ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .with_disk_usage()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_cmd(UpdateKind::OnlyIfNotSet);
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);

        self.cpu_total = if first { 0.0 } else { sys.global_cpu_usage() };
        self.used_mem = sys.used_memory();
        self.total_mem = sys.total_memory();
        self.mem_pct = (100.0 * self.used_mem as f64 / self.total_mem.max(1) as f64) as f32;
        let cores = sys.cpus().len().max(1) as f32;
        self.cur.clear();
        for p in sys.processes().values() {
            self.cur.insert(p.pid().as_u32(), p.cpu_usage() / cores);
        }
        if self.etw.is_some() {
            self.net.clear();
            for (pid, (rx, tx)) in net::drain() {
                self.net.insert(pid, (rx + tx) as f64 / dt);
            }
        }
        self.sample = self.perf.as_mut().map(|p| p.sample()).unwrap_or_default();
        self.meminfo = perf::mem_info();
        if self.want_gpu_temp || self.cfg.gpu_temp_always {
            for g in self.gpus.iter_mut() {
                g.temp = gpu::temperature(g.adapter.luid).or_else(|| {
                    if g.adapter.vendor == 0x10DE {
                        if !self.nvml_tried {
                            self.nvml_tried = true;
                            self.nvml = hw::Nvml::new();
                        }
                        self.nvml.as_ref().and_then(|n| n.temp()).map(|t| t as f32)
                    } else {
                        None
                    }
                });
            }
        } else {
            for g in self.gpus.iter_mut() {
                g.temp = None;
            }
        }
        if self.ticks % 15 == 1 {
            self.svc_pids.clear();
            for s in sys::services().into_iter().filter(|s| s.pid != 0) {
                self.svc_pids.entry(s.pid).or_default().push(s.display);
            }
        }
        if self.ticks % 2 == 1 {
            self.titles = sys::window_titles();
        }
        let user_cache = &mut self.user_cache;
        let cur = &self.cur;
        let net = &self.net;
        let titles = &self.titles;
        let gpu_by_pid = &self.sample.gpu_by_pid;
        self.procs.clear();
        self.procs.extend(sys.processes().values().map(|p| {
            let pid = p.pid().as_u32();
            let d = p.disk_usage();
            Proc {
                pid,
                ppid: p.parent().map_or(0, |x| x.as_u32()),
                name: p.name().to_string_lossy().into_owned(),
                exe: p.exe().map(|e| e.display().to_string()).filter(|e| !e.is_empty()),
                cpu: cur.get(&pid).copied().unwrap_or(0.0),
                mem: p.memory(),
                disk: if first { 0.0 } else { (d.read_bytes + d.written_bytes) as f64 / dt },
                net: net.get(&pid).copied().unwrap_or(0.0),
                gpu: gpu_by_pid.get(&pid).copied().unwrap_or(0.0),
                user: user_cache.entry(pid).or_insert_with(|| sys::process_user(pid).unwrap_or_else(|| "SYSTEM".into())).clone(),
                title: titles.get(&pid).cloned(),
            }
        }));
        self.user_cache.retain(|k, _| self.cur.contains_key(k));
        self.efficiency.retain(|p| self.cur.contains_key(p));
        self.suspended.retain(|p| self.cur.contains_key(p));

        if !first {
            push(&mut self.series.cpu, self.cpu_total);
            push(&mut self.series.mem, self.mem_pct);
            for g in self.gpus.iter_mut() {
                let smp = self.sample.gpus.get(&g.adapter.luid).cloned().unwrap_or_default();
                let ty = |k: &str| smp.types.get(k).copied().unwrap_or(0.0);
                g.util = smp.total;
                g.ded_used = smp.ded;
                g.shr_used = smp.shr;
                let s = &mut g.series;
                push(&mut s.g3d, ty("3D"));
                push(&mut s.genc, ty("VideoEncode"));
                push(&mut s.gdec, ty("VideoDecode"));
                push(&mut s.ded, (smp.ded >> 20) as f32);
            }
            for ds in &self.sample.disks {
                let i = match self.disks.iter().position(|d| d.number == ds.number) {
                    Some(i) => i,
                    None => {
                        self.disks.push(DiskState {
                            number: ds.number,
                            letters: ds.letters.clone(),
                            info: hw::disk_info_for(ds.number),
                            formatted: hw::volumes_total(&ds.letters),
                            active: 0.0,
                            rd: 0.0,
                            wr: 0.0,
                            ms: 0.0,
                            s_active: Default::default(),
                            s_rd: Default::default(),
                            s_wr: Default::default(),
                        });
                        self.disks.len() - 1
                    }
                };
                let d = &mut self.disks[i];
                (d.letters, d.active, d.rd, d.wr, d.ms) = (ds.letters.clone(), ds.active, ds.rd, ds.wr, ds.ms);
                push(&mut d.s_active, ds.active);
                push(&mut d.s_rd, (ds.rd / 1_048_576.0) as f32);
                push(&mut d.s_wr, (ds.wr / 1_048_576.0) as f32);
            }
            self.disks.retain(|d| self.sample.disks.iter().any(|s| s.number == d.number));
            self.disks.sort_by_key(|d| d.number);
            for n in &self.sample.nics {
                let i = match self.nics.iter().position(|x| x.name == n.name) {
                    Some(i) => i,
                    None => {
                        self.nics.push(NicState { name: n.name.clone(), rx: 0.0, tx: 0.0, bw: 0.0, s_rx: Default::default(), s_tx: Default::default() });
                        self.nics.len() - 1
                    }
                };
                let x = &mut self.nics[i];
                (x.rx, x.tx, x.bw) = (n.rx, n.tx, n.bw);
                push(&mut x.s_rx, (n.rx * 8.0 / 1000.0) as f32);
                push(&mut x.s_tx, (n.tx * 8.0 / 1000.0) as f32);
            }
            let alive: std::collections::HashSet<&String> = self.sample.nics.iter().map(|n| &n.name).collect();
            self.nics.retain(|n| alive.contains(&n.name));
        }
    }
}

pub fn process_cmd(pid: u32) -> String {
    winrust_common::proc::cmdline(pid).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_keeps_only_cap_points() {
        let mut q = VecDeque::new();
        for i in 0..(CAP + 30) {
            push(&mut q, i as f32);
        }
        assert_eq!(q.len(), CAP);
        assert_eq!(*q.front().unwrap(), 30.0);
    }

    #[test]
    fn refresh_fills_processes_and_series() {
        let mut d = Data::new(store::Settings::default());
        d.refresh();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        d.refresh();
        assert!(d.procs.len() > 20);
        assert!(d.procs.iter().any(|p| p.pid == std::process::id()));
        assert_eq!(d.series.cpu.len(), 1);
        assert!(d.meminfo.processes > 0);
    }
}
