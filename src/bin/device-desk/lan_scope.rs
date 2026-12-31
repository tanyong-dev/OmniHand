// Only canonical, parsed IPv4 addresses may enter the elevated PowerShell command.
use anyhow::{Context, Result, ensure};
use std::net::Ipv4Addr;

#[derive(Debug, PartialEq, Eq)]
pub enum Scope {
    Remove,
    Local,
    Include(Ipv4Addr, u8),
}

impl Scope {
    pub fn parse(input: &str) -> Result<Self> {
        let input = input.trim();
        if input.is_empty() {
            return Ok(Self::Local);
        }
        let (host, prefix) = input.split_once('/').unwrap_or((input, "32"));
        let ip: Ipv4Addr = host.parse().context("请输入 Mac 的私网 IPv4 地址或网段")?;
        ensure!(ip.is_private(), "仅支持私网 IPv4 地址");
        let bits: u8 = prefix.parse().context("请输入有效的网段前缀长度")?;
        let min = match ip.octets()[0] {
            10 => 8,
            172 => 12,
            _ => 16,
        };
        ensure!(
            (min..=32).contains(&bits) && bits.to_string() == prefix,
            "网段必须完全位于私网内，前缀长度应为 {min} 到 32"
        );
        let network = Ipv4Addr::from(u32::from(ip) & (u32::MAX << (32 - bits)));
        ensure!(
            network == ip,
            "请填写网段 {network}/{bits}，或只填单台 Mac 的 IP"
        );
        Ok(Self::Include(ip, bits))
    }

    pub fn extra(&self) -> String {
        match self {
            Self::Include(ip, 32) => ip.to_string(),
            Self::Include(ip, bits) => format!("{ip}/{bits}"),
            _ => String::new(),
        }
    }

    pub fn script(&self, adapter: &str, port: u16, discover: bool) -> Result<String> {
        ensure!(
            port > 0 && adapter.len() == 32 && adapter.bytes().all(|c| c.is_ascii_hexdigit()),
            "请选择用于共享的网卡"
        );
        let script = include_str!("lan.ps1")
            .replace("@PID@", &std::process::id().to_string())
            .replace("@ADAPTER@", adapter)
            .replace("@PORT@", &port.to_string())
            .replace(
                "@ALLOW@",
                if *self == Self::Remove {
                    "$false"
                } else {
                    "$true"
                },
            )
            .replace("@DISCOVER@", if discover { "$true" } else { "$false" })
            .replace("@EXTRA@", &self.extra());
        ensure!(!script.contains('"'), "局域网配置无效");
        Ok(script)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ADAPTER: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn accepts_only_explicit_private_hosts_and_networks() {
        assert_eq!(Scope::parse("  ").unwrap(), Scope::Local);
        assert_eq!(
            Scope::parse(" 192.168.1.42/32 ").unwrap().extra(),
            "192.168.1.42"
        );
        for value in [
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "172.31.255.254",
            "10.2.3.0/24",
            "192.168.0.2/31",
        ] {
            assert_eq!(Scope::parse(value).unwrap().extra(), value);
        }
        for value in [
            "Any",
            "LocalSubnet",
            "0.0.0.0/0",
            "127.0.0.1",
            "169.254.1.1",
            "172.32.0.1",
            "8.8.8.8",
            "10.0.0.0/7",
            "172.16.0.0/11",
            "192.168.0.0/15",
            "10.1.2.3/24",
            "10.0.0.0/33",
            "10.0.0.0/+8",
            "10.0.0.0/0",
            "10.0.0.1,Any",
            "10.0.0.1';exit;",
            "10.0.0.1/32/32",
            "::1",
        ] {
            assert!(Scope::parse(value).is_err(), "{value}");
        }
    }

    #[test]
    fn firewall_script_limits_extra_access_to_sharing() {
        let script = Scope::parse("10.4.0.0/16")
            .unwrap()
            .script(ADAPTER, 47321, true)
            .unwrap();
        assert!(script.contains("$extra = '10.4.0.0/16'"));
        assert!(script.contains("$sources = @('LocalSubnet')"));
        assert!(script.contains("if ($protocol -eq 'TCP' -and $extra) { $sources += $extra }"));
        assert!(script.contains("-RemoteAddress $sources"));
        assert!(script.contains("-LocalPort $port"));
        assert!(!script.contains("@EXTRA@"));
        for scope in [Scope::Local, Scope::Remove] {
            let script = scope.script(ADAPTER, 47321, false).unwrap();
            assert!(script.contains("$extra = ''"));
            assert_eq!(
                script.contains("if ($true -and ($protocol -eq 'TCP' -or $false))"),
                scope == Scope::Local
            );
        }
        assert!(Scope::Local.script("invalid", 47321, true).is_err());
        assert!(Scope::Local.script(ADAPTER, 0, true).is_err());
    }
}
