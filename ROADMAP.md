# OmniHand roadmap

[简体中文](ROADMAP.zh-CN.md) · [Home](README.md)

**One install per device.** People should be able to work directly on a live screen. Agents should get tools for windows, commands, files and logs. When control changes hands, both sides should know where the task stopped.

Mac and Windows support remote desktop control in both directions. A Mac can also pair with Windows for debugging on a trusted LAN. Live app previews accept mouse actions. The console checks each action against a fresh screenshot. The Windows host can enable desktop mouse and keyboard input for the Mac console. Replay stays read-only. SSH and SFTP use existing system configuration. The milestones below describe priorities, not release dates.

## 01 · Work directly on live video

- [x] Click, double-click, right-click, scroll and send a drag on release in the live app preview.
- [x] Stream desktop pointer movement, continuous drags, typing and shortcuts without taking screenshots for each action.
- [ ] Hold a modifier across mouse gestures.
- [ ] Map input across mixed display scales, multiple monitors and window resizes. Ask the host before going from watching to controlling an app or the desktop.
- [ ] Keep verified screenshot actions for agents. Stop on stale frames, focus loss or target changes. Replay stays read-only.

**Done when:** Dragging a timeline on the Mac updates the Windows app continuously. If sharing stops or the network drops mid-drag, no button or key stays down and no input is replayed.

## 02 · Pass control between a person and an agent

- [ ] Show the operator, target and last action. Taking over pauses agent input and shows commands, transfers and tests still in progress.
- [ ] Let the agent yield at decisions. After explicit handback, recheck the window, pixels and task state before acting again.

**Done when:** The agent starts a test build, stops at a dialog, waits for a person to resolve it and continues collecting logs without competing for the pointer, clicking twice or restarting the test.

## 03 · Connect across networks

- [ ] Verify direct connections between paired devices on separate networks using signaling and STUN only. Keep LAN operation independent of external services.
- [ ] Show connection type, latency and interruptions. Adapt video quality to the link and recheck device identity and permissions on reconnect.
- [ ] Enforce the same access rules for people and agents. Pausing sharing or removing trust on the host must stop access over either route.

**Done when:** A Mac on a mobile hotspot can reach a paired Windows PC at home, see the screen and take control without manual port forwarding, a separate VPN or another remote desktop client.

## 04 · Let either device take the lead

- [x] Let either device initiate a desktop connection using the other device’s ID and password.
- [ ] Integrate file browsing, transfers, clipboard and terminal access with separate permissions. Keep existing SSH profiles optional so basic tasks need no extra client or manually configured service.
- [ ] Ship installable builds and localized interfaces. Manual control should require neither a compiler nor an AI client.

**Done when:** Two clean machines with OmniHand installed can pair. Either can view the other, operate an app, transfer a file and check output within the agreed permissions. An agent connected through MCP can pick up the same task.

## What still makes you switch apps?

[Tell us where you get stuck](https://github.com/tanyong-dev/OmniHand/issues/new/choose) and what OmniHand should do next. Use a fictional example; omit device addresses, keys, real logs and desktop screenshots.
