use std::collections::VecDeque;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sysinfo::System;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Clone, Debug, Default)]
pub struct Metrics {
    pub cpu: Option<f32>,
    pub ram_used_gb: Option<f32>,
    pub ram_total_gb: Option<f32>,
    pub gpu: Option<f32>,
    pub gpu_name: String,
    pub vram_used_mib: Option<f32>,
    pub vram_total_mib: Option<f32>,
    pub cpu_hist: Vec<f32>,
    pub ram_hist: Vec<f32>,
    pub gpu_hist: Vec<f32>,
    pub vram_hist: Vec<f32>,
}

pub struct Telemetry {
    shared: Arc<Mutex<Metrics>>,
}

impl Telemetry {
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(Metrics {
            gpu_name: "проверка".into(),
            ..Metrics::default()
        }));
        let worker = shared.clone();
        thread::spawn(move || sample_loop(worker));
        Self { shared }
    }

    pub fn sample(&self) -> Metrics {
        self.shared
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

fn sample_loop(shared: Arc<Mutex<Metrics>>) {
    let mut sys = System::new();
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    let (gpu_name, gpu_vram) = detect_gpu();
    let mut cpu_hist = VecDeque::with_capacity(48);
    let mut ram_hist = VecDeque::with_capacity(48);
    let mut gpu_hist = VecDeque::with_capacity(48);
    let mut vram_hist = VecDeque::with_capacity(48);
    let mut gpu = None;
    let mut vram_used = None;
    let mut vram_total = None;
    let mut last_gpu = Instant::now() - Duration::from_secs(5);

    loop {
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let cpu = sys.global_cpu_usage();
        let total = sys.total_memory() as f32 / 1024.0 / 1024.0 / 1024.0;
        let used = sys.used_memory() as f32 / 1024.0 / 1024.0 / 1024.0;
        let ram_pct = if total > 0.0 { used / total * 100.0 } else { 0.0 };
        push(&mut cpu_hist, cpu);
        push(&mut ram_hist, ram_pct);

        if last_gpu.elapsed() > Duration::from_millis(1200) {
            last_gpu = Instant::now();
            if let Some((util, used_mib)) = query_gpu() {
                gpu = Some(util);
                vram_used = Some(used_mib);
                vram_total = (gpu_vram > 0.0).then_some(gpu_vram);
            }
        }
        if let Some(value) = gpu {
            push(&mut gpu_hist, value);
        }
        if let (Some(used_mib), Some(total_mib)) = (vram_used, vram_total) {
            if total_mib > 0.0 {
                push(&mut vram_hist, used_mib / total_mib * 100.0);
            }
        }

        if let Ok(mut guard) = shared.lock() {
            *guard = Metrics {
                cpu: Some(cpu),
                ram_used_gb: Some(used),
                ram_total_gb: Some(total),
                gpu,
                gpu_name: if gpu_name.is_empty() {
                    "Нет данных".into()
                } else {
                    gpu_name.clone()
                },
                vram_used_mib: vram_used,
                vram_total_mib: vram_total,
                cpu_hist: cpu_hist.iter().copied().collect(),
                ram_hist: ram_hist.iter().copied().collect(),
                gpu_hist: gpu_hist.iter().copied().collect(),
                vram_hist: vram_hist.iter().copied().collect(),
            };
        }
        thread::sleep(Duration::from_millis(350));
    }
}

fn push(buf: &mut VecDeque<f32>, value: f32) {
    if buf.len() >= 48 {
        buf.pop_front();
    }
    buf.push_back(value);
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn run_timeout(cmd: &mut Command, timeout: Duration) -> Option<String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(30)),
            Err(_) => {
                let _ = child.kill();
                let _ = reader.join();
                return None;
            }
        }
    }
    reader.join().ok()
}

/// Имя видеокарты и объём её памяти в МиБ.
pub fn detect_gpu() -> (String, f32) {
    if let Some(plan) = crate::paths::launch_plan(&crate::paths::project_root()) {
        let name = plan["gpu"].as_str().unwrap_or("").trim().to_string();
        let vram = plan["vram_mib"].as_f64().unwrap_or(0.0) as f32;
        if !name.is_empty() && vram > 0.0 {
            return (name, vram);
        }
    }
    let mut cmd = Command::new("powershell");
    hidden(&mut cmd);
    let script = r"$mem = @{}; Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}' -ErrorAction SilentlyContinue | ForEach-Object { $p = Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue; $q = $p.'HardwareInformation.qwMemorySize'; if ($p.DriverDesc -and $q -is [long]) { $mem[$p.DriverDesc] = [math]::Round($q / 1MB) } }; Get-CimInstance Win32_VideoController | ForEach-Object { '{0}|{1}' -f $_.Name, [int]$mem[$_.Name] }";
    let Ok(out) = cmd.args(["-NoProfile", "-Command", script]).output() else {
        return (String::new(), 0.0);
    };
    pick_gpu(&String::from_utf8_lossy(&out.stdout))
}

fn pick_gpu(text: &str) -> (String, f32) {
    let mut best: Option<(u8, f32, String)> = None;
    for line in text.lines() {
        let (name, vram) = line.trim().rsplit_once('|').unwrap_or((line.trim(), "0"));
        let lower = name.to_lowercase();
        let rank = if ["nvidia", "geforce", "quadro"].iter().any(|k| lower.contains(k)) {
            3
        } else if ["radeon", "amd"].iter().any(|k| lower.contains(k)) {
            if lower.contains("rx ") || lower.contains("pro ") { 3 } else { 1 }
        } else if lower.contains("intel") {
            if lower.contains("arc") && vram.trim().parse::<f32>().unwrap_or(0.0) >= 3000.0 { 2 } else { 1 }
        } else {
            continue;
        };
        let vram = vram.trim().parse::<f32>().unwrap_or(0.0);
        if best.as_ref().map_or(true, |(r, v, _)| (rank, vram) > (*r, *v)) {
            best = Some((rank, vram, name.trim().to_string()));
        }
    }
    best.map(|(_, vram, name)| (name, vram)).unwrap_or_default()
}

fn query_gpu() -> Option<(f32, f32)> {
    let mut cmd = Command::new("typeperf");
    hidden(&mut cmd);
    let Ok(out) = cmd
        .args([r"\GPU Engine(*)\Utilization Percentage", "-sc", "1"])
        .output()
    else {
        return None;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut util: f32 = 0.0;
    let mut seen = false;
    for token in text.split(|c: char| c == ',' || c == '\n' || c == '"') {
        let token = token.trim();
        if let Ok(v) = token.parse::<f32>() {
            if (0.0..=100.0).contains(&v) {
                util = util.max(v);
                seen = true;
            }
        }
    }

    let mut mem = Command::new("typeperf");
    hidden(&mut mem);
    let mut used_mib = 0.0_f32;
    if let Ok(mem_out) = mem
        .args([r"\GPU Adapter Memory(*)\Dedicated Usage", "-sc", "1"])
        .output()
    {
        let text = String::from_utf8_lossy(&mem_out.stdout);
        for token in text.split(|c: char| c == ',' || c == '\n' || c == '"') {
            if let Ok(v) = token.trim().parse::<f64>() {
                if v > 1024.0 {
                    used_mib = used_mib.max((v / 1024.0 / 1024.0) as f32);
                }
            }
        }
    }
    if !seen && used_mib <= 0.0 {
        return None;
    }
    Some((util.min(100.0), used_mib))
}

#[cfg(test)]
mod tests {
    use super::pick_gpu;

    #[test]
    fn picks_discrete_gpu_of_any_vendor() {
        assert_eq!(pick_gpu("Microsoft Remote Display Adapter|0\r\nAMD Radeon RX 9070|16304\r\n"), ("AMD Radeon RX 9070".into(), 16304.0));
        assert_eq!(pick_gpu("Intel(R) UHD Graphics|128\nNVIDIA GeForce RTX 4060|8188"), ("NVIDIA GeForce RTX 4060".into(), 8188.0));
        assert_eq!(pick_gpu("Intel(R) Arc(TM) A770 Graphics|16256").1, 16256.0);
        assert_eq!(pick_gpu("Microsoft Basic Display Adapter|0").0, "");
    }
}
