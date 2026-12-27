<p align="center">
  <img src="docs/assets/omnihand.svg" alt="OmniHand — MCP / SSH / SFTP" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a>
  <br>
  <a href="https://tanyong-dev.github.io/OmniHand/?lang=zh">项目主页</a> · <a href="https://github.com/tanyong-dev/OmniHand/releases/tag/v0.16.0">下载 v0.16.0</a>
</p>

**OmniHand 让你和 AI 在同一个 Mac 控制台上操作 Windows 电脑。** 你可以看实时画面，把任务交给 AI，遇到需要判断的地方再亲自接手。接入已有的 SSH 配置后，还可以执行命令、传输文件。

> “在测试机启动演示版，打开设置页并截图，把新增日志和 GPU 占用发给我。遇到弹窗就停下，等我来处理。”

**开发预览版 · macOS → Windows x64** · 客户端界面为中文，目前支持局域网连接。双向互控是后续目标。

[快速开始](#快速开始) · [路线图](ROADMAP.zh-CN.md) · [完整手册](docs/guide.zh-CN.md) · [安全说明](SECURITY.md) · [参与贡献](CONTRIBUTING.md)

## 人和 AI，一起完成一件事

| 你可以 | AI 可以 |
| :--- | :--- |
| 实时查看窗口，回看最近 30 秒的画面 | 找到应用窗口，截图、操作并核对结果 |
| 对照 CPU、内存、GPU 和日志排查问题 | 按进程核对测试任务，收集输出 |
| 选择可信的测试包 | 在 2–8 台已连接的电脑上并行运行同一份经过校验的程序 |
| 使用已有的 OpenSSH 配置 | 以对应账户的权限执行命令、传输文件 |

控制台与 MCP 共用配对连接。当前**整屏只读**，键鼠操作需要选中应用窗口并获取一次性截图。Windows 端随时可以暂停共享。

## 路线图

**我们希望每台设备装一个 OmniHand 就够了。** AI 卡在弹窗时，你能直接接手；人在外面时，也不用为了连回电脑再装另一款远控软件。

| 现在 | 接下来要做的事 |
| :--- | :--- |
| 实时视频用于观察，操作需要新截图 | **视频直控**：在实时画面上移动鼠标、拖拽、滚动和连续输入，整屏控制单独授权 |
| 同一局域网直接连接 | **外网互联**：验证设备身份，优先直连，必要时通过加密中继连接 |
| Mac 控制 Windows；SSH 依赖已有配置和服务 | **双向互控**：先补齐 Windows 控制 Mac，让文件和终端也能在应用内完成配置 |
| 人与 AI 共用同一个会话 | **交接控制权**：人接手时暂停 AI 输入；交还时让 AI 重新观察当前画面再继续 |

[查看路线图和具体验收场景 →](ROADMAP.zh-CN.md)

## 快速开始

准备同一可信局域网内的两台电脑，均安装 Git 和稳定版 Rust，使用同一版本的源码构建。

### 1. Windows · 开启共享

在 Windows x64 上安装 MSVC C++ 构建工具和 Windows SDK，然后在 PowerShell 运行：

```powershell
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
cargo build --locked --release --bin device-desk --bin device-agent
.\target\release\device-desk.exe
```

选择局域网地址，保留默认的「审批授权」，点击「开启共享」。默认端口为 TCP 47321。

### 2. Mac · 连接设备

在 macOS 14 或更高版本上安装带 Swift 的 Xcode 命令行工具，然后运行：

```sh
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
bash scripts/build-console.sh
open bin/OmniHand.app
```

添加 Windows 地址，点击「连接设备」。首次配对时，核对两端全部 8 组校验码再确认。选择「窗口」即可预览应用，无需配置 SSH。

### 3. 让 AI 做一次只读检查

在 Mac 点击「复制 MCP 配置」，添加到支持 stdio MCP 的 AI 客户端，保持控制台运行。试着说：

> 列出已配对设备，查看已连接测试机的 CPU 和 GPU 占用。不要打开应用或发送键鼠操作。

两台设备直接通信。AI 客户端可能把工具结果发送给模型服务商，分享桌面、日志或 SSH 权限前请先阅读[安全说明](SECURITY.md)。

## 一起改进 OmniHand

我们分享 OmniHand，希望下一位开发者能少走一点弯路。一份最小复现、一句更清楚的翻译、一次不同显示器上的验证，都是有价值的贡献。欢迎查看[贡献指南](CONTRIBUTING.md)和[本地扩展](docs/extensions.md)。

## 许可证 · [MITNC-1.1](LICENSE)

我们相信，受益于公共知识的人也应当尊重他人获取和分享知识的机会。除许可证第 2 条列明的排除对象外，个人和企业都可以按条款免费使用、修改和分发 OmniHand，包括商用。再分发时请保留版权声明、完整许可证及相关标识。

MITNC 中的 **NC 指 No Capture**。第 2 条根据特定行为限制部分 AI 机构及相关方的授权，因此这是一份源码可见许可证，不符合 OSI 的开源定义。具体范围以[许可证原文](LICENSE)为准。
