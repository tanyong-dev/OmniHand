# OmniHand · MCP field guide

[Home](../README.md) · [中文工具表](guide.zh-CN.md#用-ai-调试已配对设备) · [Security](../SECURITY.md)

## Connect from a Mac

Pair in the console first. **复制 MCP 配置** copies the exact path for this installation. Merge the server entry into your client's configuration; keep your other servers. Keep the Mac app open and Windows sharing active. If you move the app, copy the configuration again.

For clients that use `mcpServers`, this is an **example**. Substitute the absolute path to your app:

```json
{
  "mcpServers": {
    "device-lab": {
      "command": "/path/to/OmniHand.app/Contents/MacOS/device-lab",
      "args": ["mcp-lab"]
    }
  }
}
```

The executable and server key still use `device-lab` for compatibility. The stdio process connects to the local Mac console. It does not need a separate network port.

## From an instruction to a verified action

Example: *“Find the running demo, open its Settings tab, and tell me whether it loaded.”*

1. Call `device_list`. Match the intended device; use its `deviceId` as `device_id`. Use `device_connect` if needed and `device_status` to check approval.
2. Use `device_windows` and `device_focus_app` to identify the app. If multiple windows match, check the PID and candidate before selecting. Wait for an active target.
3. Use `device_capture`. Identify the tab in this image, then pass its pixel coordinates and this image's `frame` to `device_input`. The frame expires after 30 seconds and is single-use.
4. Inspect the returned image. If the outcome is unclear, capture again before considering another action. Never infer success just because input was sent.
5. Use `device_disconnect` when the session should end. This stops associated tasks and reconnect attempts; it keeps the pairing.

## Tool map

| Goal | Tools |
| :--- | :--- |
| Inventory and session | `device_list` · `device_connect` · `device_status` · `device_capabilities` · `device_disconnect` |
| Find and select | `device_windows` · `device_processes` · `device_focus_app` · `device_open_app` · `device_window_lock` · `device_close_app` |
| Watch without input | `device_view_desktop` · `device_preview` · `device_replay` |
| Interact with one app | `device_capture` · `device_input` · `device_click` |
| Send a package and run it | `device_send_zip` · `device_apps` · `device_run` · `device_run_status` · `device_follow_run` · `device_logs` · `device_stop_run` |
| Compare 2–8 connected devices | `device_run_parallel` · `device_parallel_status` |
| Optional OpenSSH | `device_ssh_exec` · `device_ssh_terminal` · `device_ssh_write` · `device_ssh_read` · `device_ssh_stop` · `device_sftp` |
| Approved local extensions | `extension_list` · `extension_install` · `extension_enable` · `extension_call` · `extension_disable` · `extension_remove` |

**Preview and replay never authorize input.** Sending a ZIP does not run it. A parallel launch requires the same registered package and expected SHA-256 on each device. Check each result and run ID separately before taking further action.

For SSH, set a host alias in the Mac device editor. It must resolve to the paired machine's LAN IPv4 address. Verify the host key and configure noninteractive login in OpenSSH first. File transfer needs SFTP. The remote account's permissions apply outside the test folder as well.
