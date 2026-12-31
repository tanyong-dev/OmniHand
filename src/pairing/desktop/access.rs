use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Ask,
    Full,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ask => "审批授权",
            Self::Full => "完全授权",
        }
    }
    fn marker(self) -> &'static [u8] {
        match self {
            Self::Ask => b"ask",
            Self::Full => b"full",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Action {
    Performance,
    View,
    Click,
    Zip,
    Logs,
    Incident,
    Project,
    RunWindow,
    FindApp,
    ManageApp,
    AppWindow,
    Desktop,
    DesktopControl,
}
impl Action {
    fn from_wire(raw: &[u8]) -> Option<Self> {
        if raw == monitor::EXTENDED {
            return Some(Self::Performance);
        }
        [
            Self::Performance,
            Self::View,
            Self::Click,
            Self::Zip,
            Self::Logs,
            Self::Incident,
            Self::Project,
            Self::RunWindow,
            Self::FindApp,
            Self::ManageApp,
            Self::AppWindow,
            Self::Desktop,
            Self::DesktopControl,
        ]
        .into_iter()
        .find(|a| a.wire() == raw)
    }
    fn wire(self) -> &'static [u8] {
        match self {
            Self::Performance => monitor::SCOPE,
            Self::View | Self::Click => window::scope(self == Self::Click),
            Self::Project => project::SCOPE,
            Self::RunWindow => project::WINDOW,
            Self::FindApp => focus::FIND,
            Self::ManageApp => focus::MANAGE,
            Self::AppWindow => focus::WINDOW,
            Self::Desktop => window::DESKTOP,
            Self::DesktopControl => window::DESKTOP_CONTROL,
            Self::Zip => bundle::SCOPE,
            Self::Logs | Self::Incident => logs::scope(self == Self::Incident).0,
        }
    }
    pub fn row(self) -> usize {
        match self {
            Self::Performance => 0,
            Self::View
            | Self::Click
            | Self::RunWindow
            | Self::AppWindow
            | Self::Desktop
            | Self::DesktopControl => 1,
            Self::FindApp | Self::ManageApp => 5,
            Self::Zip => 2,
            Self::Project => 4,
            Self::Logs | Self::Incident => 3,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Project => "测试应用",
            Self::RunWindow => "本次测试窗口",
            Self::FindApp => "查找应用",
            Self::ManageApp => "打开或关闭应用",
            Self::AppWindow => "跟随并操作应用",
            Self::Desktop => "只读桌面",
            Self::DesktopControl => "桌面控制",
            Self::Performance => "查看整机性能",
            Self::View => "查看选定窗口",
            Self::Click => "查看和操作选定窗口",
            Self::Zip => "保存一个 ZIP，不解压或运行",
            Self::Logs => "读取新增日志",
            Self::Incident => "读取新增日志并在异常时保存日志及窗口截图（最多 3 次）",
        }
    }
    fn matches(self, op: &Operation) -> bool {
        match op {
            Operation::Project { .. } => self == Self::Project,
            Operation::RunWindow => self == Self::RunWindow,
            Operation::FindApp => self == Self::FindApp,
            Operation::ManageApp => self == Self::ManageApp,
            Operation::AppWindow => self == Self::AppWindow,
            Operation::Desktop => self == Self::Desktop,
            Operation::DesktopControl => self == Self::DesktopControl,
            Operation::Performance => self == Self::Performance,
            Operation::Receive { .. } => self == Self::Zip,
            Operation::Logs { events, .. } => {
                self == if *events { Self::Incident } else { Self::Logs }
            }
            #[cfg(windows)]
            Operation::Window { click, .. } => {
                self == if *click { Self::Click } else { Self::View }
            }
            Operation::Workspace(_) => false,
            #[cfg(all(test, unix))]
            Operation::TestPanel => self == Self::Click,
        }
    }
}

pub struct Request {
    pub action: Action,
    pub deadline: Instant,
    stopped: Arc<AtomicBool>,
    reply: Sender<Result<Operation, &'static str>>,
}
impl Request {
    pub fn live(&self) -> bool {
        Instant::now() < self.deadline && !self.stopped.load(Ordering::Acquire)
    }
    pub fn reject(self, why: &'static str) {
        let _ = self.reply.send(Err(why));
    }
    pub fn grant(self, op: Operation) -> bool {
        self.live() && self.action.matches(&op) && self.reply.send(Ok(op)).is_ok()
    }
}
// An identifier correlates two authenticated connections. It conveys no authority
// on its own: the paired Noise peer and the exact grant must also match.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Continuation {
    id: String,
    ssh: bool,
    identity: [u8; 32],
    disconnected: Option<std::time::SystemTime>,
}
impl Continuation {
    fn valid(&self) -> bool {
        self.disconnected
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d < Duration::from_secs(600))
    }
    pub(super) fn for_restart(mut self) -> Option<Self> {
        self.disconnected
            .get_or_insert_with(std::time::SystemTime::now);
        self.valid().then_some(self)
    }
    fn matches(&self, new: &Self) -> bool {
        self.valid() && self.identity == new.identity && self.id == new.id && self.ssh == new.ssh
    }
}
// Memory only. No upload path, input frame, extension session or SSH job survives.
pub(super) struct Suspended {
    owner: Continuation,
    runs: Option<runs::Runs>,
    targets: targets::Targets,
}
impl Suspended {
    pub(super) fn expired(&self) -> bool {
        !self.owner.valid()
    }
    fn restore(mut self, request: &Continuation) -> Option<(runs::Runs, targets::Targets)> {
        if !self.owner.matches(request) || !self.runs.as_ref()?.resume() {
            return None;
        }
        Some((self.runs.take()?, std::mem::take(&mut self.targets)))
    }
}
impl Drop for Suspended {
    fn drop(&mut self) {
        if let Some(runs) = self.runs.take() {
            runs.cancel();
            runs.finish();
        }
    }
}
impl Worker {
    pub(super) fn workspace(
        &self,
        stream: TcpStream,
        mode: Mode,
        p2p: bool,
        psk: Option<[u8; 32]>,
    ) -> Result<()> {
        let paired = self.record.try_exists()?;
        ensure!(!p2p || paired != psk.is_some(), "设备配对状态已更改");
        let peer = if p2p {
            "P2P 直连".to_owned()
        } else {
            stream.peer_addr()?.ip().to_string()
        };
        let mut session = self.pair_with_key(
            stream,
            hub::PURPOSE,
            &format!(
                "{}。Mac 可按名称查找、打开和关闭应用、查看桌面和窗口列表、操作应用，勾选桌面控制后可操作整屏，也可调试性能、文件、测试包并管理本机批准的扩展，含已配置的 SSH。同一调试断线 10 分钟内可恢复，暂停共享即结束。",
                mode.name()
            ),
            psk.as_ref(),
        )?;
        let request = session.recv()?;
        let (verb, id) = match request.iter().position(|b| *b == b':').map(|n| {
            (
                &request[..n],
                std::str::from_utf8(&request[n + 1..]).unwrap_or(""),
            )
        }) {
            Some((verb, id)) => {
                ensure!(window::valid(id), "调试编号无效");
                (verb, Some(id.to_owned()))
            }
            None => (request.as_slice(), None),
        };
        let (resume, ssh) = match verb {
            b"connect" => (false, false),
            b"connect-ssh" => (false, true),
            b"resume" => (true, false),
            b"resume-ssh" => (true, true),
            _ => bail!("连接请求无效"),
        };
        ensure!(!p2p || !ssh, "P2P 直连不支持 SSH");
        let Transport::Direct(_, state) = &session.io else {
            bail!("无设备身份")
        };
        let identity: [u8; 32] = state
            .get_remote_static()
            .context("无配对记录")?
            .try_into()?;
        let mode = if paired && *self.control.trusted_peer.lock().unwrap() == Some(identity) {
            Mode::Full
        } else {
            mode
        };
        let requested = id.map(|id| Continuation {
            id,
            ssh,
            identity,
            disconnected: None,
        });
        let approved = {
            let mut current = self.control.continuity.lock().unwrap();
            let ok = paired
                && (mode == Mode::Full
                    || current
                        .as_ref()
                        .zip(requested.as_ref())
                        .is_some_and(|(previous, new)| previous.matches(new)));
            if !resume {
                current.take();
            }
            ok
        };
        if resume && !approved {
            session.send(b"manual")?;
            bail!("原调试已结束，请从 Mac 重新发起")
        }
        if mode == Mode::Ask && paired && !resume {
            session.send(b"pending")?;
            session.until = Instant::now() + VERIFY + SETUP;
            let extra = if ssh {
                "包含 SSH 命令执行及双向传输，权限由 SSH 账户决定。"
            } else {
                ""
            };
            let renewal = if requested.is_some() {
                "同一调试断线 10 分钟内可恢复。暂停共享即结束。"
            } else {
                "断开后重新审批。"
            };
            let notice = format!(
                "已配对的 Mac   ·   {peer} 请求调试\n{extra}可查看桌面、操作应用、监控、收包、读日志和管理扩展。勾选桌面控制后可操作整屏。{renewal}\n始终允许将启用完全授权，含已配置的 SSH，重开应用自动共享。"
            );
            if let Err(e) = self.ask(notice, Instant::now() + VERIFY, false) {
                let _ = session.send(b"denied");
                return Err(e);
            }
        }
        self.control.check()?;
        *self.control.current_peer.lock().unwrap() = Some(identity);
        // Return the host's saved decision on this very connection. A dropped
        // dialog, cancelled pairing or failed save must never imply full access.
        let mut mode = mode;
        if mode == Mode::Ask && self.remember.swap(false, Ordering::AcqRel) {
            let (ack, saved) = mpsc::channel();
            self.tx
                .send(Event::SaveTrust(ack))
                .map_err(|_| anyhow::anyhow!("界面已退出"))?;
            saved.recv_timeout(SETUP).context("保存信任超时")?;
            self.control.check()?;
            if *self.control.trusted_peer.lock().unwrap() == Some(identity) {
                mode = Mode::Full;
            }
        }
        if ssh {
            session.send(if mode == Mode::Ask {
                b"ask-ssh"
            } else {
                b"full-ssh"
            })?;
            self.status("设备身份已验证 · SSH");
        } else {
            session.send(mode.marker())?;
            self.status("设备身份已验证");
        }
        if mode == Mode::Ask {
            *self.control.continuity.lock().unwrap() = requested.clone();
        }
        let saved = self.control.suspended.lock().unwrap().take();
        let (runs, targets) = saved
            .and_then(|saved| {
                if !resume {
                    return None;
                }
                saved.restore(requested.as_ref()?)
            })
            .unwrap_or_default();
        let ended = AtomicBool::new(false);
        let mut tasks = Vec::<(usize, thread::JoinHandle<()>)>::new();
        let result = hub::serve(
            session,
            || {
                ended.store(true, Ordering::Release);
                self.control.continuity.lock().unwrap().take();
            },
            |lane, scope| {
                tasks.retain(|(_, t)| !t.is_finished());
                if scope == extensions::SCOPE {
                    if tasks.iter().any(|(row, _)| *row == 7) {
                        lane.reject("扩展任务进行中");
                        return Ok(());
                    }
                    let root = self.record.parent().context("设备目录不可用")?.to_owned();
                    let tx = self.tx.clone();
                    tasks.push((
                        7,
                        thread::Builder::new()
                            .name("workspace-extensions".into())
                            .spawn(move || {
                                let _ = extensions::host(lane, &root, ssh, &tx);
                            })?,
                    ));
                    return Ok(());
                }
                // A video worker can consume only a live, single-use window offer on this link.
                #[cfg(windows)]
                if scope == video::SCOPE || scope == video::LEGACY {
                    let legacy = scope == video::LEGACY;
                    if tasks.iter().any(|(row, _)| *row == 6) {
                        lane.reject("已有视频预览");
                        return Ok(());
                    }
                    tasks.push((
                        6,
                        thread::Builder::new()
                            .name("workspace-video".into())
                            .spawn(move || {
                                if let Err(e) = video::host(lane, legacy) {
                                    eprintln!("视频结束 {e:#}");
                                }
                            })?,
                    ));
                    return Ok(());
                }
                let Some(action) = Action::from_wire(scope) else {
                    lane.reject("未知操作");
                    return Ok(());
                };
                if tasks.iter().any(|(row, _)| *row == action.row()) {
                    lane.reject("已有其他调试任务");
                    return Ok(());
                }
                let tx = self.tx.clone();
                let control = self.control.clone();
                let extended = scope == monitor::EXTENDED;
                let manager = runs.clone();
                let targets = targets.clone();
                tasks.push((
                    action.row(),
                    thread::Builder::new()
                        .name("workspace-feature".into())
                        .spawn(move || {
                            let result =
                                feature(lane, action, &tx, &control, &manager, &targets, extended);
                            let _ = tx.send(Event::Activity(
                                action,
                                false,
                                result.err().map(|e| e.to_string()),
                            ));
                        })?,
                ));
                Ok(())
            },
        );
        if let Some(active) = self.control.continuity.lock().unwrap().as_mut() {
            active.disconnected = Some(std::time::SystemTime::now());
        }
        let interrupted = result.is_err()
            && !ended.load(Ordering::Acquire)
            && self.control.check().is_ok()
            && requested.is_some();
        if !interrupted {
            runs.cancel();
        }
        for (_, task) in tasks {
            let _ = task.join();
        }
        if interrupted
            && self.control.check().is_ok()
            && let Some(mut owner) = requested
        {
            owner.disconnected = Some(std::time::SystemTime::now());
            runs.suspend();
            *self.control.suspended.lock().unwrap() = Some(Suspended {
                owner,
                runs: Some(runs),
                targets: targets.suspended(),
            });
        } else {
            runs.cancel();
            runs.finish();
        }
        result
    }
}
fn feature(
    lane: hub::Lane,
    action: Action,
    tx: &Sender<Event>,
    control: &Control,
    runs: &runs::Runs,
    targets: &targets::Targets,
    extended: bool,
) -> Result<()> {
    let deadline = Instant::now() + SETUP;
    let stop = lane.stopped.clone();
    let (reply, rx) = mpsc::channel();
    tx.send(Event::Access(Request {
        action,
        deadline,
        stopped: stop.clone(),
        reply,
    }))
    .map_err(|_| anyhow::anyhow!("界面已退出"))?;
    let op = loop {
        control.check()?;
        lane.check()?;
        if Instant::now() >= deadline {
            lane.reject("Windows 设备端未响应");
            bail!("设备端未响应")
        }
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(Ok(op)) => break op,
            Ok(Err(reason)) => {
                lane.reject(reason);
                bail!("{reason}")
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => {
                lane.reject("请求已取消");
                bail!("请求已取消")
            }
        }
    };
    ensure!(
        action.matches(&op) && Instant::now() < deadline,
        "请求已变更或超时"
    );
    control.check()?;
    let ready = tx.clone();
    let notify = move || {
        let _ = ready.send(Event::Activity(action, true, None));
    };
    match op {
        Operation::Project { folder } => runs.handle(lane.accept()?, &folder, tx),
        Operation::FindApp => targets.find(lane.accept()?),
        Operation::ManageApp => targets.manage(lane.accept()?, &stop, tx),
        Operation::Desktop => window::agent::desktop(lane.accept()?, &stop, false, notify),
        Operation::DesktopControl => window::agent::desktop(lane.accept()?, &stop, true, notify),
        Operation::AppWindow => targets.open(lane.accept()?, &stop, tx, notify),
        Operation::RunWindow => runs.window(lane.accept()?, &stop, notify),
        #[cfg(all(test, unix))]
        Operation::TestPanel => window::agent::present(
            lane.accept()?,
            &stop,
            true,
            || Ok(window::agent::tests::Panel::default()),
            notify,
        ),
        Operation::Workspace(_) => bail!("非法请求"),
        Operation::Performance => monitor::transmit_version(lane.accept()?, notify, extended),
        Operation::Receive { folder } => {
            let Ok(dir) = lab::root(&folder) else {
                lane.reject("Windows 接收目录不可用");
                bail!("接收目录无效")
            };
            let mut s = lane.accept()?;
            let offer = bundle::read_offer(&mut s)?;
            notify();
            let path = bundle::store(s, &dir, offer, &stop, |n| {
                let _ = tx.send(Event::Status(format!("已接收 {n}%")));
            })?;
            runs.uploaded(path.clone());
            let _ = tx.send(Event::Saved(path));
            Ok(())
        }
        Operation::Logs { folder, name, .. } => {
            let file = lab::root(&folder)
                .and_then(|d| lab::member(&d, &name, "log"))
                .and_then(|p| Ok(File::open(p)?));
            let Ok(file) = file else {
                lane.reject("Windows 日志文件不可用");
                bail!("无法打开日志")
            };
            logs::stream(lane.accept()?, file, notify)
        }
        #[cfg(windows)]
        Operation::Window { target, click } => {
            if target.follow(click).is_err() {
                lane.reject("应用已变化，请重新调用 device_focus_app");
                bail!("窗口已变化")
            }
            window::agent::present(
                lane.accept()?,
                &stop,
                click,
                move || target.follow(click),
                notify,
            )
        }
    }
}

#[cfg(test)]
#[test]
fn continuation_is_bound_to_identity_and_disconnect_deadline() {
    use std::time::SystemTime;
    let mut state = Continuation {
        id: window::identifier().unwrap(),
        ssh: true,
        identity: [7; 32],
        disconnected: None,
    };
    let request = state.clone();
    assert!(!state.matches(&request));
    state.disconnected = Some(SystemTime::now());
    assert!(state.matches(&request));
    let mut other = request.clone();
    other.identity = [8; 32];
    assert!(!state.matches(&other));
    state.disconnected = Some(SystemTime::now() - Duration::from_secs(601));
    assert!(!state.matches(&request));
    assert!(state.clone().for_restart().is_none());
    state.disconnected = Some(SystemTime::now() + Duration::from_secs(3600));
    assert!(!state.matches(&request));
}
