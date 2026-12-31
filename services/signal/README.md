# OmniHand 协调服务

独立的 Rust 服务。Nginx 终止 TLS，网站根目录可保留现有文件，无需 PHP 或数据库。客户端在 `src/pairing/signal.rs` 指定域名和路径。更换域名时同步更新两端并重新构建。

## 部署

在仓库根目录为 x86-64 Linux 构建。

```sh
rustup target add x86_64-unknown-linux-musl
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld cargo build --locked --release --manifest-path services/signal/Cargo.toml --target x86_64-unknown-linux-musl
```

1. 将 `services/signal/target/x86_64-unknown-linux-musl/release/omnihand-signal` 安装到服务器的 `/usr/local/bin/omnihand-signal`，权限 755。将本目录的同名 systemd 单元安装到 `/etc/systemd/system/`。以管理员身份运行 `systemctl daemon-reload` 和 `systemctl enable --now omnihand-signal`。更新程序后只需重启该单元。
2. 确保域名直接解析到支持 UDP 的服务器 IPv4，并配置有效的 HTTPS 证书。仅在本站 server 块内包含 `omnihand-signal.conf`。宝塔站点使用 `/www/server/panel/vhost/nginx/extension/signal.tanyarc.com/`。用该站点所属的 Nginx 检查配置，成功后重载。保留 TCP 17443 仅监听回环。
3. 在服务器和云防火墙中允许站点 HTTPS 和 UDP 3478。STUN 仅回答 IPv4 Binding，单独运行在 UDP 上。无需开放设备共享端口。

## 运行与验证

- `systemctl is-active omnihand-signal` 检查进程。普通 HTTPS 请求访问 `/v1/signal` 会收到 426，仅支持 WebSocket 升级。
- `cargo test --locked --manifest-path services/signal/Cargo.toml` 验证在线查询、单次邀请和 STUN 应答。
- 在 Mac 上先运行 `bash scripts/test-console.sh` 构建 Swift 测试程序，然后运行 `cargo test --locked --lib pairing::signal:: -- --ignored --nocapture`，使用临时身份和真实服务验证 STUN、在线状态、加密邀请、本机两端 QUIC 通信及关闭连接。真实跨网验收还需将配对后的 Mac 切到手机热点，保持 Windows 在另一网络，确认 P2P 画面、输入和暂停共享。
- 下线时停止并禁用该单元，移除该站点的专用 include，检查并重载 Nginx。按需撤销专用 UDP 3478 规则，保留站点现有 HTTPS 配置。

## 号码与存储

systemd 管理私有状态目录。请备份 `/var/lib/omnihand-signal/ids.db`，升级时保留此文件。服务把安装凭据的 SHA-256 摘要映射为随机、不重复的 9 位设备 ID。单进程使用原子替换写入，最多 10 万条，每分钟最多新增 12 条，已分配号码的查询独立于新增限额。在线测试也会分配测试号码。

Windows 通过 DPAPI 保护本地安装凭据。调试配对使用独立的 10 分钟一次性密码，Mac 和 Windows 依据设备 ID 与该密码派生信令密钥和 Noise 预共享密钥。v0.21 起，一次性调试密码验证成功即保存配对信任并授予完全调试权限。撤销时需要单独解除配对。

远程桌面使用另一套密码规则。应用默认启动即上线，有效密码可直接授权桌面控制。控制端收到首帧后会保存该设备的重连密钥。详见[双向远程桌面](../../docs/guide.zh-CN.md#双向远程桌面)和[安全说明](../../SECURITY.md)。

服务在内存中按配对标识登记在线状态。每个邀请只返回一次应答，邀请最多 512 字节，应答最多 2048 字节。服务可见公网地址、稳定的配对标识与时间信息。地址内容由客户端加密。无 TURN、画面或工作区数据通道。关闭服务会影响新的跨网协调，局域网和已建立的设备直连不依赖服务持续运行。
