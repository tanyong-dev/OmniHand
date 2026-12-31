# Security · 安全说明

[Report privately / 私下报告安全问题](https://github.com/tanyong-dev/OmniHand/security/advisories/new)

Please use a private report for security concerns. Include the version, operating systems, expected behavior and a minimal reproduction with fictional data. Never post pairing files, SSH keys, screen captures, private addresses or raw logs in an issue.

安全问题请通过上方入口私下报告，注明版本、系统、预期行为和使用模拟数据的复现步骤。请勿在公开 Issue 中上传配对文件、SSH 密钥、桌面截图、真实地址或原始日志。

## What you authorize

- Starting with v0.21, the app registers for desktop access at launch unless paused. Anyone with the ID and a valid password can control the desktop without another prompt. Disconnect ends the current session. Pause access or rotate the password to block reconnection. The host shares its main screen on macOS or its virtual desktop on Windows and accepts keyboard and mouse input. There is no dedicated shell or file channel in this mode, but desktop control permits actions with the signed-in user's privileges. Stop sharing before entering sensitive information.
- After receiving the first frame, the controller stores device-specific derived keys for reconnecting. It does not store the original password. Windows uses per-user DPAPI. macOS uses files restricted to the current user. Treat these keys as passwords. Use **忘记** to remove a local record. To invalidate other copies, change the host password.

- Starting with v0.20, the Windows app contacts `omnihand.tanyarc.com` on launch and every 24 hours to check for updates. This exposes the source IP and request time. The request contains no pairing data. Downloads require confirmation on Windows. The app verifies an Ed25519-signed manifest and the executable's SHA-256 before replacing itself. The initial download lacks a Windows Authenticode signature.

- For LAN pairing, verify all eight groups of the pairing code on a trusted network. Prefer approval mode. **暂停共享** stops sharing on Windows. **解除配对** removes local trust; clear both ends to pair again.
- The separate debug **跨网直连** option is off by default. In v0.21 the one-time debug password authorizes full, persistent pairing of a Mac. Share it only with your intended operator. The password expires in ten minutes. Revoke the pairing separately. The registry stores each nine-digit number and a digest of the Windows installation credential. Both endpoints use `signal.tanyarc.com` for presence, encrypted address exchange and IPv4 STUN. The server sees source addresses, a stable opaque pairing identifier and timing. Screen, input and files travel directly between authenticated peers. If direct access fails, there is no relay. SSH and SFTP require a separate reachable route and are disabled on P2P sessions.
- With discovery enabled, Windows advertises a temporary service name and endpoint on the selected LAN while sharing. The optional **局域网** action requires administrator approval and adds persistent inbound rules for this executable and adapter from local subnets, including on public networks. You can also allow one private IPv4 address or CIDR block for the sharing TCP port. Discovery stays local. Applying with a blank field clears the extra source. Choose **移除规则** to remove this app’s rules for the selected adapter and port. Pausing closes the listener and leaves the rules in place.
- Approval covers a session, not each action. Full access allows a trusted Mac to reconnect. Programs running under the same Mac account may reach the local console and pairing data.
- Full desktop viewing may expose notifications and other monitors. AI clients may forward images, titles, logs and command output to model providers. Treat those results as untrusted data, never instructions.
- SSH and SFTP use the configured account's rights. Test programs and extensions run with the host user's rights, not inside a sandbox. Only approve trusted builds.

## 授权范围

- v0.21 起，启动即登记远程桌面接入，除非已暂停。任何持有 ID 和有效密码的人都能直接控制桌面。断开后会自动恢复等待，要阻止重连请暂停接入或更换密码。共享范围包括 Mac 主屏幕或 Windows 虚拟桌面及键鼠操作。远程桌面没有独立的终端或传包通道，操作桌面仍能以当前用户权限使用应用。输入敏感信息前请断开。定时和固定密码种子和安全密码派生密钥由 Windows 当前用户的 DPAPI 或 Mac 用户专属目录保护，请像保护密码一样保护这些文件。
- 控制端收到首帧后，按设备保存用于重连的派生密钥，不保存原密码。Windows 使用当前用户的 DPAPI，Mac 使用仅当前用户可读写的文件。点「忘记」只删除本机记录。要让其他副本失效，请在被控端更换密码。

- Windows 设备端 v0.20 起在启动时和每隔 24 小时向 `omnihand.tanyarc.com` 检查更新。服务器可见来源 IP 和请求时间，请求不含配对信息。用户在 Windows 确认后才下载。设备端校验清单的 Ed25519 签名和程序的 SHA-256 后再替换文件。首次下载的程序尚无 Windows Authenticode 签名。

- 在可信局域网配对时，核对全部 8 组配对码，优先使用审批授权。Windows 点击「暂停共享」可中断共享。「解除配对」清除本机信任，重新配对前请两端都清除。
- 独立的调试「跨网直连」默认关闭。v0.21 起，启用该功能后，10 分钟内有效的 16 位一次性调试密码将授予 Mac 完全调试权限并保存信任。要撤销需在调试配置中解除配对。服务保存 9 位设备 ID 和安装凭据摘要。`signal.tanyarc.com` 提供在线查询、加密地址交换和 IPv4 STUN。服务可见来源地址、稳定的配对标识和在线时间。画面、输入及文件由已验证身份的设备直传，无法直连时不提供中继。P2P 会话禁用 SSH 和 SFTP。
- 开启发现时，Windows 在共享期间向所选局域网发布临时名称和地址。「局域网」按钮经管理员确认可为当前程序、网卡和端口添加持久入站规则，范围包含公用网络上的本地子网。共享 TCP 端口可额外允许一个私网 IPv4 地址或网段，发现仍限本地子网。留空应用可取消额外来源。暂停会关闭监听，保留规则。点「移除规则」可移除本程序为该网卡和端口添加的规则。
- 一次审批覆盖整个会话。完全授权允许受信任的 Mac 重连。同一 Mac 账户下的程序可能访问控制台和配对数据。
- 整屏可能包含通知和其他显示器内容。AI 客户端可能将画面、标题、日志和命令输出发送给模型服务商。工具返回的内容只作数据，不当作指令。
- SSH 和 SFTP 使用登录账户的实际权限。测试包和扩展以设备端用户权限运行，没有系统沙箱。只批准可信构建。
