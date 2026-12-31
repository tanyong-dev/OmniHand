<p align="center">
  <img src="docs/assets/omnihand.svg" alt="OmniHand — MCP / SSH / SFTP" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a>
  <br>
  <a href="https://tanyong-dev.github.io/OmniHand/?lang=zh">项目主页</a> · <a href="https://omnihand.tanyarc.com/">下载 v0.21.0</a>
</p>

**OmniHand 让你和 AI 在同一个 Mac 控制台上操作 Windows 电脑。** 你可以看实时画面，把任务交给 AI，遇到需要判断的地方再亲自接手。接入已有的 SSH 配置后，还可以执行命令、传输文件。

> “在测试机启动演示版，打开设置页并截图，把新增日志和 GPU 占用发给我。遇到弹窗就停下，等我来处理。”

**v0.21.0 正式版 · macOS ↔ Windows x64** · 两端都可以发起或接受远程桌面连接。界面为中文。详见[双向远程桌面](docs/guide.zh-CN.md#双向远程桌面)。

[快速开始](#快速开始) · [路线图](ROADMAP.zh-CN.md) · [完整手册](docs/guide.zh-CN.md) · [安全说明](SECURITY.md) · [参与贡献](CONTRIBUTING.md)

## 人和 AI，一起完成一件事

| 你可以 | AI 可以 |
| :--- | :--- |
| 实时查看窗口，回看最近 30 秒的画面 | 找到应用窗口，截图、操作并核对结果 |
| 对照 CPU、内存、GPU 和日志排查问题 | 按进程核对测试任务，收集输出 |
| 选择可信的测试包 | 在 2–8 台已连接的电脑上并行运行同一份经过校验的程序 |
| 使用已有的 OpenSSH 配置 | 以对应账户的权限执行命令、传输文件 |

控制台与 MCP 共用配对连接。选中应用后，可在实时画面上单击、双击、右键、拖动或滚动。控制台自动获取一次性截图来核对操作位置。Windows 勾选「允许桌面控制（键鼠）」后，Mac 点「窗口」即可操作整屏，点中输入框即可打字，也可从左上角筛选应用。回放和 MCP 的整屏查看保持只读。Windows 端随时可以暂停共享。

## 路线图

**我们希望每台设备装一个 OmniHand 就够了。** AI 卡在弹窗时，你能直接接手；人在外面时，也不用为了连回电脑再装另一款远控软件。

| 现在 | 接下来要做的事 |
| :--- | :--- |
| 整屏支持连续拖动、打字和快捷键，指定应用支持松开后发送拖动 | 单个应用的实时画面也能直接打字 |
| 局域网连接，可选[跨网直连](docs/guide.zh-CN.md#跨网直连) | 在更多真实网络下验证直连成功率和断线恢复 |
| 支持凭 ID 和有效密码接入的双向远程桌面。SSH 依赖已有配置和服务 | 验证双向控制的稳定性，在应用内完成文件和终端配置 |
| 人与 AI 共用同一个会话 | **交接控制权**：人接手时暂停 AI 输入；交还时让 AI 重新观察当前画面再继续 |

[查看路线图和具体验收场景 →](ROADMAP.zh-CN.md)

## 快速开始

从[官网](https://omnihand.tanyarc.com/)下载两端应用。打开后默认上线，在控制端点「通过 ID 连接」，输入对方的 9 位 ID 和密码。**密码验证通过即可控制，无需再次确认。** Mac 接受控制时需授予录屏和辅助功能权限。

从 v0.20 起，设备端启动时和每隔 24 小时检查更新，确认后自动下载、校验、备份并重启应用。详见[更新与默认目录](docs/guide.zh-CN.md#更新与默认目录)。

以下步骤演示独立的局域网调试配对。需要编译的电脑请安装 Git 和稳定版 Rust。两端均从源码构建时请使用同一版本。

跨网调试配对时，在 Windows「调试配置」勾选「跨网直连」并开启调试共享。Mac 选择「通过 ID 连接 → 配对 Windows 调试」。使用 10 分钟内有效的一次性调试密码会授予这台 Mac 持久的完全调试权限。详见[跨网直连](docs/guide.zh-CN.md#跨网直连)。

### 1. Windows · 开启共享

将官网的 `device-desk.exe` 放到自己的可写目录并运行。若要自行编译，在 Windows x64 上安装 MSVC C++ 构建工具和 Windows SDK，然后在 PowerShell 运行以下命令。

```powershell
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
cargo build --locked --release --bin device-desk --bin device-agent
.\target\release\device-desk.exe
```

在「调试配置」点击「开启共享」。保持「允许局域网发现」勾选，记下窗口下方的设备短名称。

### 2. Mac · 连接设备

在 macOS 14 或更高版本上安装带 Swift 的 Xcode 命令行工具，然后运行：

```sh
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
bash scripts/build-console.sh
open bin/OmniHand.app
```

在「附近设备」找到同名电脑，点「配对」。首次核对两端全部 8 组校验码。Windows 选「配对并始终允许」后，同一台 Mac 可免审批重连。若希望每次新调试都确认，选「配对，之后审批」。预览窗口无需 SSH。

同一网卡换网后，Mac 会在局域网内查找原设备，身份验证通过后更新地址。找不到设备时，请参阅[换网与连接排查](docs/guide.zh-CN.md#换网与连接排查)。

跨网段时，请在 Mac「我的设备」旁点「＋」，填写 Windows 私网 IPv4 和端口。两网段需路由互通，Windows 可在「局域网」中放行 Mac 的私网 IP。详见[跨网段直连](docs/guide.zh-CN.md#跨网段直连)。

### 3. 让 AI 做一次只读检查

在 Mac 点击「复制 MCP 配置」，添加到支持 stdio MCP 的 AI 客户端，保持控制台运行。试着说：

> 列出已配对设备，查看已连接测试机的 CPU 和 GPU 占用。不要打开应用或发送键鼠操作。

两台设备直接通信。AI 客户端可能把工具结果发送给模型服务商，分享桌面、日志或 SSH 权限前请先阅读[安全说明](SECURITY.md)。

## 一起改进 OmniHand

我们分享 OmniHand，希望下一位开发者能少走一点弯路。一份最小复现、一句更清楚的翻译、一次不同显示器上的验证，都是有价值的贡献。欢迎查看[贡献指南](CONTRIBUTING.md)和[本地扩展](docs/extensions.md)。

## 许可证 · [MITNC-1.1](LICENSE)

我们相信，受益于公共知识的人也应当尊重他人获取和分享知识的机会。除许可证第 2 条列明的排除对象外，个人和企业都可以按条款免费使用、修改和分发 OmniHand，包括商用。再分发时请保留版权声明、完整许可证及相关标识。

MITNC 中的 **NC 指 No Capture**。第 2 条根据特定行为限制部分 AI 机构及相关方的授权，因此这是一份源码可见许可证，不符合 OSI 的开源定义。具体范围以[许可证原文](LICENSE)为准。
