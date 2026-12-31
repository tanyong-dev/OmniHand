// Build the small Win32 resource table without requiring Visual Studio on macOS.
// The Windows linker accepts .res directly, including PNG icons.
use std::{env, fs, path::PathBuf};
#[path = "platform/windows/dialog.rs"]
mod dialog;

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for n in [0xffff, kind, 0xffff, id, 0, 0, 0, 0, 0, 0, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    out.extend(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=platform/windows/dialog.rs");
    println!("cargo:rerun-if-changed=platform/windows/DeviceLab.png");
    println!("cargo:rerun-if-changed=platform/windows/agent.manifest");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = fs::read("platform/windows/DeviceLab.png").unwrap();
    let manifest = fs::read("platform/windows/agent.manifest").unwrap();
    let mut group = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    group.extend((icon.len() as u32).to_le_bytes());
    group.extend(1u16.to_le_bytes());
    let mut bytes = vec![];
    resource(&mut bytes, 0, 0, &[]);
    resource(&mut bytes, 3, 1, &icon);
    resource(&mut bytes, 5, 101, &dialog::template());
    resource(&mut bytes, 5, 102, &dialog::lan_template());
    resource(&mut bytes, 14, 1, &group);
    resource(&mut bytes, 24, 1, &manifest);
    let res = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("device-desk.res");
    fs::write(&res, bytes).unwrap();
    println!("cargo:rustc-link-arg-bin=device-desk={}", res.display());
}
