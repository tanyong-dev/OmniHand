<p align="center">
  <img src="docs/assets/omnihand.svg" alt="OmniHand — MCP / SSH / SFTP" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a>
  <br>
  <a href="https://tanyong-dev.github.io/OmniHand/?lang=en">Homepage</a> · <a href="https://github.com/tanyong-dev/OmniHand/releases/tag/v0.21.0">Download v0.21.0</a>
</p>

**OmniHand lets you and your AI agent operate a Windows PC from the same Mac console.** Watch a live window, hand a task to your agent over MCP, and take over when you need to. Optional SSH and SFTP bring the shell and files into the same workflow.

> “Run the demo build on my test PC. Open Settings, take a screenshot, and show me the new log lines and GPU usage. Stop if a dialog appears.”

**v0.21.0 · macOS ↔ Windows x64** · Either device can initiate or receive a remote desktop connection. The native UI is in Chinese.

[Build & pair](#quick-start) · [Roadmap](ROADMAP.md) · [MCP tools](docs/mcp.md) · [Security](SECURITY.md) · [Contribute](CONTRIBUTING.md) · [中文手册](docs/guide.zh-CN.md)

## One task, two ways to work

| You can… | Your agent can… |
| :--- | :--- |
| Watch a live window or rewind up to 30 seconds | Find a window, capture it, send one input and inspect the result |
| Compare CPU, memory, GPU and logs | Match a process to a test run and collect its output |
| Choose a trusted test package | Launch the same verified build on 2–8 connected PCs |
| Use an existing OpenSSH profile | Run a command or transfer files using that account |

The native console and MCP share a paired session. Click, double-click, right-click, drag or scroll in a live app preview. The console automatically checks each action against a fresh, single-use screenshot. Enable 允许桌面控制 on Windows to click and type on the live desktop in the Mac console. The top-left menu filters the view to one app. Replay and MCP desktop viewing stay read-only. You can pause sharing on Windows at any time.

## Roadmap

**One install on each device should be enough.** You should be able to take over where the agent stopped, without opening a second remote desktop, terminal or file transfer app.

| Today | Next steps · planned |
| :--- | :--- |
| Desktop dragging, typing and shortcuts | Type directly into the single-app live view |
| Trusted LAN pairing and opt-in direct connections across networks | Test direct connectivity and recovery across different NATs |
| OmniHand supports password-authenticated desktop control in either direction. SSH requires an existing profile and service. | Test reliability in both directions and bring file transfer and terminal setup into the app. |
| People and agents share one session | **Hand off control.** Pause agent input, take over, then let the agent recheck the screen before resuming. |

[See the milestones and acceptance scenarios →](ROADMAP.md)

## Quick start

Download [both apps](https://omnihand.tanyarc.com/). They go online at launch by default. Choose **通过 ID 连接** and enter the other device’s nine-digit ID and password. **A valid password grants desktop control without another prompt.** Mac hosts need Screen Recording and Accessibility permissions.

Run the Windows app from a writable folder. From v0.20 the app checks for updates at launch and every 24 hours. Confirm on Windows to download, verify, back up and restart the app.

The steps below cover separate debugging access on a trusted LAN. Install Git and stable Rust on each machine where you build from source. Use the same revision when building both apps.

For remote debugging across networks, enable **跨网直连** under **调试配置** on Windows and start sharing. On Mac, select **通过 ID 连接 → 配对 Windows 调试**. The one-time debug password expires in ten minutes and grants the Mac full, persistent debugging access.

### 1. Windows · share a device

If building from source, install the MSVC C++ build tools and Windows SDK on Windows x64 and run the following in PowerShell.

```powershell
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
cargo build --locked --release --bin device-desk --bin device-agent
.\target\release\device-desk.exe
```

Under **调试配置**, click **开启共享** (Start sharing). Leave **允许局域网发现** enabled and note the short name shown on Windows.

### 2. Mac · connect the console

On macOS 14 or later, install Xcode Command Line Tools with Swift, then run:

```sh
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
bash scripts/build-console.sh
open bin/OmniHand.app
```

Find the matching name under **附近设备** (Nearby devices) and click **配对** (Pair). Compare all eight groups of the pairing code on both screens. On Windows, choose **配对并始终允许** to remember the Mac and resume sharing on launch and network changes, or **配对，之后审批** to approve each new session. The Mac verifies the paired identity before saving a new address. SSH is optional for screen sharing.

For routed private subnets, click **＋** next to **我的设备** on the Mac and enter the Windows IPv4 address and sharing port. If needed, allow the Mac’s private IPv4 address under **局域网** on Windows. Nearby discovery stays on the local subnet.

### 3. Give your agent a first task

Click **复制 MCP 配置** (Copy MCP config) on the Mac. Add the copied configuration to a client that supports stdio MCP and keep the console open. Try a read-only request first:

> List my paired devices. On the connected test PC, show the current CPU and GPU readings. Do not open apps or send input.

The console talks directly to the PC. Your AI client may send tool results to its model provider. Review [what gets shared](SECURITY.md) before sharing a desktop, logs or SSH access.

## Build with us

If you got an unusual app working, tell us how. A small reproduction, a clearer translation or a test on another display setup can save the next person hours. See [contributing](CONTRIBUTING.md) and the [local extension guide (中文)](docs/extensions.md).

## License · [MITNC-1.1](LICENSE)

We believe that those who benefit from public knowledge should respect others’ ability to access and share it. Except for parties excluded by Section 2, individuals and businesses may use, modify and distribute OmniHand free of charge under the license, including for commercial purposes. Keep the copyright notice, full license and required identifiers when redistributing it.

**NC stands for No Capture.** Section 2 restricts certain AI organizations and related parties based on their conduct. These restrictions make the license source available, outside the OSI definition of open source. See the [full license](LICENSE) for the exact terms.
