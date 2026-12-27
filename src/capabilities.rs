// Core policy, shared by the device and controller. Only the host resolves paths.
use serde::{Deserialize, Serialize};
pub const API: u32 = 1;
pub struct Policy {
    pub id: &'static str,
    pub entry: &'static str,
    pub capability: &'static str,
    pub tool: &'static str,
}
pub const REGISTRY: &[Policy] = &[Policy {
    id: "device-lab.browser",
    entry: "browser.exe",
    capability: "browser.detect",
    tool: "browser_probe",
}];
pub const CORE: &[&str] = &[
    "device.pair",
    "workspace.encrypted",
    "application.manage",
    "window.capture",
    "desktop.view",
    "window.input",
    "window.lock",
    "video.replay",
    "process.visible",
    "performance.vram",
    "test.resume",
    "test.parallel",
    "performance.basic",
    "logs.tail",
    "package.transfer",
    "test.run",
    "video.preview",
    "extension.manage",
];
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op", deny_unknown_fields)]
pub enum Request {
    Capabilities,
    List,
    Install { id: String },
    Enable { id: String },
    Disable { id: String },
    Remove { id: String },
    Call { id: String, tool: String },
}
