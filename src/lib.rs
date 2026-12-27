#![forbid(unsafe_code)]

use std::{env::consts, fmt, io::Read, thread};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub const MAX_REPORT: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceInfo {
    os: String,
    arch: String,
    logical_cpus: u32,
}

impl DeviceInfo {
    pub fn local() -> Result<Self> {
        // Preserve the wire names used by the original Go agent.
        Ok(Self {
            os: match consts::OS {
                "macos" => "darwin",
                other => other,
            }
            .into(),
            arch: match consts::ARCH {
                "aarch64" => "arm64",
                "x86_64" => "amd64",
                "x86" => "386",
                other => other,
            }
            .into(),
            logical_cpus: thread::available_parallelism()?.get().try_into()?,
        })
    }

    pub fn read(input: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        input.take(MAX_REPORT as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_REPORT, "报告超过 4096 字节");
        let info: Self = serde_json::from_slice(&bytes).context("设备报告格式错误")?;
        // Never reflect terminal escape sequences from a peer.
        for field in [&info.os, &info.arch] {
            ensure!(
                (1..=32).contains(&field.len())
                    && field
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "设备字段不合法"
            );
        }
        ensure!(info.logical_cpus > 0, "逻辑处理器数量不合法");
        Ok(info)
    }
}

impl fmt::Display for DeviceInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}/{} · {} 个逻辑处理器",
            self.os, self.arch, self.logical_cpus
        )
    }
}

pub mod capabilities;
#[cfg(any(windows, test))]
mod extension_runtime;
pub mod metrics;
pub mod pairing;
