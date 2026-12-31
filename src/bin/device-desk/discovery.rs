//! Publish only the interface selected in the sharing dialog. Never advertise
//! the machine name, user name, stable device identifier or a pairing key.
use anyhow::{Result, ensure};
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::{
    net::{IpAddr, SocketAddrV4},
    path::Path,
};

pub struct Advertisement {
    daemon: ServiceDaemon,
    name: String,
}

impl Advertisement {
    pub fn label(&self) -> String {
        format!("Windows · {}", self.name[..6].to_ascii_uppercase())
    }
    pub fn publish(endpoint: &str, record: &Path) -> Result<Self> {
        let addr: SocketAddrV4 = endpoint.parse()?;
        ensure!(addr.ip().is_private(), "仅在局域网发布");
        let instance = device_lab::pairing::window::identifier()?;
        let tag = device_lab::pairing::trust::discovery_tag(record, &instance, addr)?;
        let ip = IpAddr::V4(*addr.ip());
        let mut info = ServiceInfo::new(
            "_omnihand._tcp.local.",
            &instance,
            &format!("oh-{instance}.local."),
            ip,
            addr.port(),
            &[("tag", tag.as_str())][..],
        )?;
        info.set_interfaces(vec![IfKind::Addr(ip)]);
        info.set_host_ttl(30)?;
        info.set_other_ttl(30)?;
        let service = Self {
            name: info.get_fullname().to_owned(),
            daemon: ServiceDaemon::new()?,
        };
        service.daemon.disable_interface(IfKind::All)?;
        service.daemon.enable_interface(IfKind::Addr(ip))?;
        service.daemon.register(info)?;
        Ok(service)
    }
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.name);
        let _ = self.daemon.shutdown();
    }
}
