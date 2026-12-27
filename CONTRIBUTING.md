# Contributing · 参与贡献

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md)

**What still makes you open another app?** Describe the task, what you expected and where you had to switch tools. A minimal reproduction, translation or test on a different monitor is welcome. Check the [roadmap](ROADMAP.md) before starting a large change.

**你在哪一步还要打开其他软件？** 欢迎把场景、预期结果和中断的位置告诉我们。一个最小复现、一处翻译改进、一次不同缩放比例下的验证，都能帮到下一位用户。较大的改动请先参考[路线图](ROADMAP.zh-CN.md)。

## Before submitting · 提交之前

- Use synthetic data. Do not attach device records, personal paths, real desktop images or logs. Use [private reporting](SECURITY.md) for security issues.<br>
  请用模拟数据，避免上传设备记录、个人路径、真实截图和原始日志。安全问题请[私下报告](SECURITY.md)。
- Keep pull requests focused. Describe the platform, what passed and what you could not verify. Keep the three READMEs aligned when changing setup or supported platforms.<br>
  每个 PR 聚焦一件事，说明验证平台、结果和未验证部分。安装方式或支持平台有变化时，请同步三版首页。
- Check the [license](LICENSE) and only contribute material you can share under its terms.<br>
  请阅读[许可证](LICENSE)，只提交你有权按该许可分享的内容。

## Local checks · 本地检查

From the repository root on macOS / 在 Mac 项目根目录执行：

```sh
cargo fmt --check
cargo test --locked
bash scripts/build-console.sh
bash scripts/test-console.sh
```

The console tests use loopback fixtures. Real Windows desktop behavior requires a separate interactive test. See [Windows checks](docs/guide.zh-CN.md#开发检查).

控制台测试使用本机回环模拟设备。Windows 真机窗口行为需单独在已解锁的交互桌面验证，见[开发检查](docs/guide.zh-CN.md#开发检查)。
