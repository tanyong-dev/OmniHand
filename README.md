<p align="center">
  <img src="docs/assets/omnihand.svg" alt="OmniHand — MCP / SSH / SFTP" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a>
  <br>
  <a href="https://tanyong-dev.github.io/OmniHand/?lang=en">Homepage</a> · <a href="https://github.com/tanyong-dev/OmniHand/releases/tag/v0.16.0">Download v0.16.0</a>
</p>

**OmniHand lets you and your AI agent operate a Windows PC from the same Mac console.** Watch a live window, hand a task to your agent over MCP, and take over when you need to. Optional SSH and SFTP bring the shell and files into the same workflow.

> “Run the demo build on my test PC. Open Settings, take a screenshot, and show me the new log lines and GPU usage. Stop if a dialog appears.”

**Developer preview · macOS → Windows x64** · The native UI is in Chinese. Our goal is for either device to take control. Today the Mac is the controller.

[Build & pair](#quick-start) · [Roadmap](ROADMAP.md) · [MCP tools](docs/mcp.md) · [Security](SECURITY.md) · [Contribute](CONTRIBUTING.md) · [中文手册](docs/guide.zh-CN.md)

## One task, two ways to work

| You can… | Your agent can… |
| :--- | :--- |
| Watch a live window or rewind up to 30 seconds | Find a window, capture it, send one input and inspect the result |
| Compare CPU, memory, GPU and logs | Match a process to a test run and collect its output |
| Choose a trusted test package | Launch the same verified build on 2–8 connected PCs |
| Use an existing OpenSSH profile | Run a command or transfer files using that account |

The native console and MCP share a paired session. **The full desktop is view-only.** Input targets an application window using a fresh, single-use screenshot. You can pause sharing on Windows at any time.

## Roadmap

**One install on each device should be enough.** You should be able to take over where the agent stopped, without opening a second remote desktop, terminal or file transfer app.

| Today | Next steps · planned |
| :--- | :--- |
| Live video for viewing; input tied to a fresh capture | **Control on live video.** Move the pointer, type, drag and scroll directly in the stream, including a separately authorized desktop mode. |
| Direct connections on a trusted LAN | **Across networks.** Connect over the internet with verified device identities, direct connections when possible and encrypted relay fallback. |
| Mac controls Windows. SSH requires an existing profile and service. | **Either device can lead.** Start with Windows → Mac. Bring file transfer and terminal setup into the app. |
| People and agents share one session | **Hand off control.** Pause agent input, take over, then let the agent recheck the screen before resuming. |

[See the milestones and acceptance scenarios →](ROADMAP.md)

## Quick start

Use two trusted machines on the same LAN. Install Git and a current stable Rust toolchain on both. Build from the same revision.

### 1. Windows · share a device

Use a Windows x64 desktop with the MSVC C++ build tools and Windows SDK. In PowerShell:

```powershell
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
cargo build --locked --release --bin device-desk --bin device-agent
.\target\release\device-desk.exe
```

Select the LAN address, keep approval mode (`审批授权`), then click **开启共享** (Start sharing). The default port is TCP 47321.

### 2. Mac · connect the console

On macOS 14 or later, install Xcode Command Line Tools with Swift, then run:

```sh
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
bash scripts/build-console.sh
open bin/OmniHand.app
```

Add the Windows address and click **连接设备** (Connect). Compare all eight groups of the pairing code on both screens before confirming. Choose **窗口** (Window) to preview an app. SSH is optional.

### 3. Give your agent a first task

Click **复制 MCP 配置** (Copy MCP config) on the Mac. Add the copied configuration to a client that supports stdio MCP and keep the console open. Try a read-only request first:

> List my paired devices. On the connected test PC, show the current CPU and GPU readings. Do not open apps or send input.

The console talks directly to the PC. Your AI client may send tool results to its model provider. Review [what gets shared](SECURITY.md) before sharing a desktop, logs or SSH access.

## Build with us

If you got an unusual app working, tell us how. A small reproduction, a clearer translation or a test on another display setup can save the next person hours. See [contributing](CONTRIBUTING.md) and the [local extension guide (中文)](docs/extensions.md).

## License · [MITNC-1.1](LICENSE)

We believe that those who benefit from public knowledge should respect others’ ability to access and share it. Except for parties excluded by Section 2, individuals and businesses may use, modify and distribute OmniHand free of charge under the license, including for commercial purposes. Keep the copyright notice, full license and required identifiers when redistributing it.

**NC stands for No Capture.** Section 2 restricts certain AI organizations and related parties based on their conduct. These restrictions make the license source available, outside the OSI definition of open source. See the [full license](LICENSE) for the exact terms.
