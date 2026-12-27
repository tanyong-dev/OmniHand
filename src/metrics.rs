//! Only aggregate device statistics. No process list, paths, or window titles.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::fmt;
use sysinfo::{Gpus, System};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Gpu {
    model: String,
    usage_percent: Option<f32>,
    dedicated_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sample {
    pub cpu_percent: Option<f32>,
    pub used_bytes: u64,
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedicated_used_bytes: Option<u64>,
    pub gpus: Vec<Gpu>,
}

fn valid_percent(p: f32) -> bool {
    (0.0..=100.0).contains(&p)
}

impl Sample {
    pub(crate) fn parse(data: &[u8]) -> Result<Self> {
        let report: Self = serde_json::from_slice(data)?;
        ensure!(
            report.gpus.len() <= 8
                && report.used_bytes <= report.total_bytes
                && report.cpu_percent.is_none_or(valid_percent),
            "性能数据超出范围"
        );
        for g in &report.gpus {
            ensure!(
                g.model.len() <= 96
                    && g.model.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
                    && g.usage_percent.is_none_or(valid_percent),
                "显卡信息无效"
            );
        }
        Ok(report)
    }
}

impl fmt::Display for Sample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let percent = |n: Option<f32>| n.map(|p| format!("{p:.1}%")).unwrap_or_else(|| "—".into());
        write!(
            f,
            "CPU {} · 内存 {}/{} MiB",
            percent(self.cpu_percent),
            self.used_bytes >> 20,
            self.total_bytes >> 20
        )?;
        for gpu in &self.gpus {
            write!(f, " · {} {}", gpu.model, percent(gpu.usage_percent))?;
        }
        Ok(())
    }
}

pub struct Sampler {
    #[cfg(windows)]
    vram: Option<device_window::Vram>,
    system: System,
    gpus: Option<Gpus>,
}

impl Sampler {
    pub fn new() -> Result<Self> {
        let mut system = System::new()?;
        system.refresh_cpu_usage();
        Ok(Self {
            #[cfg(windows)]
            vram: device_window::Vram::open(),
            system,
            gpus: Gpus::new_with_refreshed_list().ok(),
        })
    }

    pub fn read(&mut self) -> Sample {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        if let Some(list) = &mut self.gpus {
            list.refresh(true);
        }
        let gpus = self
            .gpus
            .iter()
            .flat_map(|list| list.iter())
            .take(8)
            .map(|g| {
                let label = g.model().or_else(|| g.vendor()).unwrap_or("GPU");
                let model = label
                    .chars()
                    .filter(|c| c.is_ascii_graphic() || *c == ' ')
                    .take(96)
                    .collect();
                Gpu {
                    model,
                    usage_percent: g.usage().filter(|&v| valid_percent(v)),
                    // Capacity only. Per-process allocation must not be reported as system load.
                    dedicated_bytes: g.total_memory(),
                }
            })
            .collect();
        let cpu = self.system.global_cpu_usage();
        Sample {
            cpu_percent: (!self.system.cpus().is_empty() && valid_percent(cpu)).then_some(cpu),
            used_bytes: self.system.used_memory(),
            total_bytes: self.system.total_memory(),
            #[cfg(windows)]
            dedicated_used_bytes: self.vram.as_mut().and_then(|v| v.usage()),
            #[cfg(not(windows))]
            dedicated_used_bytes: None,
            gpus,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_is_not_zero() {
        let sample=Sample::parse(br#"{"cpuPercent":null,"usedBytes":12,"totalBytes":24,"gpus":[{"model":"Partial","usagePercent":null,"dedicatedBytes":null}]}"#).unwrap();
        assert!(sample.cpu_percent.is_none());
        assert!(sample.gpus[0].usage_percent.is_none());
        assert!(sample.to_string().contains("Partial —"));
    }

    #[test]
    fn rejects_bad_readings_and_terminal_sequences() {
        let text = r#"{"cpuPercent":1,"usedBytes":12,"totalBytes":24,"gpus":[{"model":"GPU","usagePercent":50,"dedicatedBytes":null}]}"#;
        for bad in [
            text.replace("12", "125"),
            text.replace("50", "101"),
            text.replace("GPU", r"\u001b[2J"),
            text.replace("50", "-1"),
        ] {
            assert!(Sample::parse(bad.as_bytes()).is_err());
        }
    }
}
