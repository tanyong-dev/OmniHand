# OmniHand 本地扩展 · API 1

0.15.0 将通用调试功能留在核心，专用工具独立构建。Mac 控制台和 MCP 共用当前连接，Windows 负责校验、安装和运行。Browser 0.1.0 是第一个可选包，只提供浏览器安装检测。开发版未接入扩展市场、在线安装或自动升级。

## 试用 Browser

1. 在 Mac 运行 `bash scripts/build-browser.sh`。需使用与 Windows 核心交叉编译相同的 Rust 和 Zig 环境。输出目录为 `target/packages/device-lab.browser`，末行给出清单 SHA-256。Browser 的依赖由单独的 Cargo.lock 锁定。
2. 将该目录和 `scripts/stage-browser.ps1` 放在 Windows 同一目录。使用预构建 ZIP 时先解压。从可信构建记录独立取得脚本、包和清单的摘要并核对。同一下载包附带的摘要不能证明发布者身份。
3. 在 Windows 当前用户的 PowerShell 中，进入解压目录，执行下方命令。重复预置会停止，避免覆盖已批准的版本。
4. 两端用 0.15.0 连接后，在 Mac 点「扩展」→「安装」→「启用」，再在更多菜单选择 `browser_probe`。停用后不能再次调用。卸载保留本地包，方便重装。未预置时显示「缺少本地包」。

```powershell
$expected = Read-Host "输入可信构建记录中的清单 SHA-256"
.\stage-browser.ps1 -Package .\device-lab.browser -ExpectedManifestSha256 $expected
```

检测仅检查 Program Files、Program Files (x86) 和当前用户 LocalAppData 中的 Chrome、Edge 常见程序路径，读取 EXE 版本。不会打开浏览器、读取浏览器个人资料或访问网页。返回空数组只表示这些位置没有命中。CDP、页面操作、控制台和网络事件尚未接入。

## AI 调用

所有调用都传入 `device_id`，沿用已建立的完全授权或审批授权连接。安装、启停、卸载和调用共用该连接，无需按功能再配对。宿主可暂停共享或解除配对。扩展安装和启用状态保存在设备上，断开后不自动卸载。

| 调用 | 附加参数与结果 |
| --- | --- |
| `device_capabilities` | API、设备端版本、平台、核心能力、SSH 配置标记及扩展状态。配置标记不代表 SSH 已连通 |
| `extension_list` | 返回已登记的扩展与启用工具。状态为 missing、available、disabled、ready 或 blocked |
| `extension_install` | `extension_id=device-lab.browser`，仅安装本机已批准的包，默认停用 |
| `extension_enable`、`extension_disable`、`extension_remove` | 同一扩展 ID。卸载遇到未知文件时保留目录 |
| `extension_call` | 附带 `extension_id` 和已启用的 `tool=browser_probe`，读取 `result.browsers` |

## 实现边界

- `src/capabilities.rs` 登记核心能力、扩展 ID、入口、权限和工具名。当前采用固定注册表，新增工具类型需要更新核心策略。清单模板见 `extensions/browser/extension.toml`。
- `src/pairing/extensions.rs` 在已有加密连接中开独立通道。同一连接每次只处理一个扩展请求。没有新增监听端口。管理接口不收远端路径、URL、程序参数或信任摘要。
- `src/extension_runtime/package.rs` 校验 Windows 本机目录、清单摘要、API、入口、权限、工具和 EXE 摘要。以 `%LOCALAPPDATA%\DeviceLab` 为根，`catalog\<id>` 保存包，`approved\<id>` 存放清单摘要，`installed\<id>` 保存安装副本和启用标记。安装先写临时目录再改名，启用与调用前重新校验。
- `src/extension_runtime/process.rs` 每次调用创建一个进程，stdin 收一条 JSON 后关闭，stdout 返回一个 JSON 对象，最长 3072 字节。执行限时 4 秒，任务退出即回收，断线时取消。当前仅支持 `startup="on-demand"` 和 `idle_timeout=0`。
- 浏览器进程协议的输入示例为 `{"api":1,"tool":"browser_probe"}`，输出示例为 `{"api":1,"result":{"browsers":[]}}`。
- 独立进程隔离部分故障，扩展仍以宿主账户运行。本地摘要不能阻止同一账户同时改写包与信任记录。当前未提供操作系统沙箱或发行者签名验证。仅预置可信的本地构建。
- 实时预览沿用核心的视频通道。高级录制、UI Automation、原生断点、图形分析和引擎集成留作后续扩展。设备登记仍需提供地址。SSH 复用已有 OpenSSH 配置。

## 体积与复测

预算按十进制 MB 计算。Windows 单文件核心最多 15 MB，Mac arm64 ZIP 最多 25 MB。运行 `python3 tests/check_packages.py 产物目录` 核对体积、归档结构、元数据和 Browser 摘要。未调用 Browser 时不启动扩展进程。

Windows 空闲工作集目标 50 MB。在独立测试目录运行 `desktop_smoke.ps1 -IdleOnly` 可用临时配置测量启动和暂停共享后约一分钟的工作集、私有提交、CPU 时间及句柄数，仅需同目录的 device-desk.exe。使用 `-MeasureIdle` 会接着执行常规配对和重连测试，需准备相应的 fixture.exe。测试结束后再取 result.txt，避免其他进程读写冲突。对照同机、同登录环境的工作集，分别记录私有提交与物理驻留。

Windows 设备端主窗口唯一可编辑的输入是数字端口。主窗口及现有控件不关联输入法上下文，避免在聚焦时载入额外输入组件。新增自由文本输入框时须保留其输入法支持。暂停共享且工作线程退出后停止状态轮询。

Mac 空闲目标 100 MB。执行 `bash scripts/test-console.sh` 之后可用 `python3 tests/idle_mac.py` 采样独立测试界面及子进程的 RSS。该值包含可能重复计入的共享内存，未覆盖前台实际操作或视频播放。

`cargo test --locked` 覆盖清单、权限、摘要、停用、异常退出及超时。Windows 隔离测试包包含 stage-browser.ps1、extension.toml、browser.exe 和 sums 时，desktop_smoke.ps1 还会在临时目录中检查完整生命周期。
