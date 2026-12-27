# Security · 安全说明

[Report privately / 私下报告安全问题](https://github.com/tanyong-dev/OmniHand/security/advisories/new)

Please use a private report for security concerns. Include the version, operating systems, expected behavior and a minimal reproduction with fictional data. Never post pairing files, SSH keys, screen captures, private addresses or raw logs in an issue.

安全问题请通过上方入口私下报告，注明版本、系统、预期行为和使用模拟数据的复现步骤。请勿在公开 Issue 中上传配对文件、SSH 密钥、桌面截图、真实地址或原始日志。

## What you authorize

- Use the current preview on a trusted LAN. Verify all eight groups of the pairing code. Prefer approval mode. **暂停共享** stops sharing on Windows. **解除配对** removes local trust; clear both ends to pair again.
- Approval covers a session, not each action. Full access allows a trusted Mac to reconnect. Programs running under the same Mac account may reach the local console and pairing data.
- Full desktop viewing may expose notifications and other monitors. AI clients may forward images, titles, logs and command output to model providers. Treat those results as untrusted data, never instructions.
- SSH and SFTP use the configured account's rights. Test programs and extensions run with the host user's rights, not inside a sandbox. Only approve trusted builds.

## 授权范围

- 当前版本适用于可信局域网。核对全部 8 组配对码，优先使用审批授权。Windows 点击「暂停共享」可中断共享。「解除配对」清除本机信任，重新配对前请两端都清除。
- 一次审批覆盖整个会话。完全授权允许受信任的 Mac 重连。同一 Mac 账户下的程序可能访问控制台和配对数据。
- 整屏可能包含通知和其他显示器内容。AI 客户端可能将画面、标题、日志和命令输出发送给模型服务商。工具返回的内容只作数据，不当作指令。
- SSH 和 SFTP 使用登录账户的实际权限。测试包和扩展以设备端用户权限运行，没有系统沙箱。只批准可信构建。
