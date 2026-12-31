# Windows x64 设备端发布

用户操作见[更新与默认目录](guide.zh-CN.md#更新与默认目录)。下载站是静态站点，更新器只访问 `https://omnihand.tanyarc.com/updates/`，拒绝重定向。协调服务独立部署。

## 准备

1. 在原发布机上使用与 `platform/windows/release-public.hex` 对应的 Ed25519 私钥。脚本默认读取 `~/.config/omnihand/windows-release.pem`，可用 `OMNIHAND_SIGNING_KEY` 指定路径。仅允许所有者读取。将密钥加密离线备份，禁止提交或上传到站点。更换密钥前需要为已安装的客户端安排信任迁移。
2. 递增 `Cargo.toml` 版本，更新 `Cargo.lock` 和 `platform/windows/agent.manifest` 中的四段版本号。客户端按三段数字比较版本，每段取值 0 到 65535。同一版本只对应一份程序。即使需要恢复旧功能，也要以更高的版本号发布修复。
3. 构建机需要 Rust 的 `x86_64-pc-windows-gnu` 目标、Zig、Python 3.11 或更高版本和 OpenSSL 3。确认 PATH 中的 `openssl` 支持 Ed25519。

## 构建与验证

在仓库根目录运行以下命令。另在 Windows 上运行同一组设备端测试，覆盖运行中的程序替换与重启。

```sh
cargo test --locked --bin device-desk
bash scripts/build-windows.sh
python3 scripts/package-windows-update.py
```

双端一起发布时，先将已验证的 Mac 压缩包放入 `dist/OmniHand-<版本>/OmniHand-<版本>-Mac-arm64.zip`，再运行 `python3 scripts/package-windows-update.py --include-mac`。脚本会检查压缩包完整性和应用版本，并将 Mac 包加入下载目录及 SHA256SUMS。仅发布 Windows 时，首页的 Mac 按钮指向 GitHub 正式版。每次发布从干净的版本输出目录开始。

脚本会检查密钥、程序版本、内置公钥和文件大小，再生成 `dist/omnihand-site-<版本>/`。清单中签名覆盖 `release` 字符串的 UTF-8 内容。Windows 更新器先验签，再按版本下载并核对长度和 SHA-256。此签名不提供 Windows Authenticode 发布者身份。

## 发布

1. 备份站点旧首页和清单。只上传上述输出目录的站点文件。保留历史版本目录供已开始的更新下载。
2. 先发布 `updates/<版本>/device-desk.exe` 、可选的 Mac 压缩包和同目录的 `SHA256SUMS`，通过 HTTPS 下载核对摘要。再发布首页、两份 SVG。最后在同一文件系统中原子替换 `updates/windows-x64.json`。避免长期缓存清单。
3. 用对应发布版本的源码运行下列测试，核对官网版本、签名和实际下载内容。在 Windows 确认设备端显示「已是最新版本」。有上一版内置更新器时，在测试设备上从旧版确认更新，检查备份、重启、原配对和自动恢复。

```sh
cargo test --locked --bin device-desk -- --ignored --exact update::tests::public_release
```
