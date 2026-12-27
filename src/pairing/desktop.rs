//! The host owns all listeners and the exact resources offered to its paired Mac.
use super::{
    lab::{self, bundle, logs},
    monitor, *,
};
use std::{
    fs::File,
    path::PathBuf,
    sync::{
        Mutex,
        mpsc::{Receiver, Sender},
    },
};

mod access;
mod runs;
mod targets;
pub use access::*;
#[derive(Clone)]
pub enum Operation {
    Workspace(Mode),
    Project {
        folder: String,
    },
    RunWindow,
    FindApp,
    ManageApp,
    AppWindow,
    Desktop,
    #[cfg(all(test, unix))]
    TestPanel,
    Performance,
    #[cfg(windows)]
    Window {
        click: bool,
        target: device_window::Selection,
    },
    Receive {
        folder: String,
    },
    Logs {
        folder: String,
        name: String,
        events: bool,
    },
}

pub enum Event {
    Access(Request),
    #[cfg(windows)]
    AppSelected(device_window::Selection),
    #[cfg(windows)]
    AppClosed,
    Activity(Action, bool, Option<String>),
    Waiting(String),
    Status(String),
    Verify(Question),
    Saved(PathBuf),
    RunState(String),
    Extension(String),
    End(Result<()>),
}

pub struct Question {
    pub pairing: bool,
    pub text: String,
    pub deadline: Instant,
    reply: Sender<bool>,
}
impl Question {
    pub fn answer(self, approved: bool) {
        let _ = self.reply.send(approved && Instant::now() < self.deadline);
    }
}

#[derive(Default)]
struct Control {
    current_peer: Mutex<Option<[u8; 32]>>,
    trusted_peer: Mutex<Option<[u8; 32]>>,
    continuity: Mutex<Option<Continuation>>,
    suspended: Mutex<Option<access::Suspended>>,
    stopped: Arc<AtomicBool>,
    connection: Mutex<Option<TcpStream>>,
}
impl Control {
    fn check(&self) -> Result<()> {
        ensure!(!self.stopped.load(Ordering::Acquire), "已停止");
        Ok(())
    }
    fn cancel(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(socket) = self.connection.lock()
            && let Some(s) = socket.as_ref()
        {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

pub struct Job {
    control: Arc<Control>,
    pub events: Receiver<Event>,
}

impl Job {
    pub fn start(value: &str, operation: Operation, record: PathBuf) -> Result<Self> {
        let addr = address(value)?;
        let listener =
            TcpListener::bind(addr).context("无法监听，请检查本机 IP 和端口是否被占用")?;
        Self::spawn(listener, operation, record)
    }
    pub fn restore(value: &str, mode: Mode, record: PathBuf, state: Continuation) -> Result<Self> {
        let listener = TcpListener::bind(address(value)?).context("无法恢复监听")?;
        Self::spawn_with(listener, Operation::Workspace(mode), record, Some(state))
    }
    /// Called only by the local device UI after the host chooses permanent trust.
    pub fn trust_current(&self) -> Result<()> {
        self.control.check()?;
        let current = self.control.current_peer.lock().unwrap();
        let identity = current.context("设备连接已结束")?;
        *self.control.trusted_peer.lock().unwrap() = Some(identity);
        Ok(())
    }
    pub fn interrupted(&self) -> bool {
        self.control
            .suspended
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| !s.expired())
    }
    pub fn checkpoint(&self) -> Option<Continuation> {
        self.control.continuity.lock().ok()?.clone()?.for_restart()
    }
    fn spawn(listener: TcpListener, operation: Operation, record: PathBuf) -> Result<Self> {
        Self::spawn_with(listener, operation, record, None)
    }
    fn spawn_with(
        listener: TcpListener,
        operation: Operation,
        record: PathBuf,
        state: Option<Continuation>,
    ) -> Result<Self> {
        listener.set_nonblocking(true)?;
        let control = Arc::new(Control {
            continuity: Mutex::new(state),
            ..Control::default()
        });
        let (tx, events) = mpsc::channel();
        let worker = Worker {
            record,
            control: control.clone(),
            tx,
        };
        thread::Builder::new()
            .name("device-session".into())
            .spawn(move || {
                let result = worker.listen(listener, operation);
                worker.control.suspended.lock().unwrap().take();
                // Close the cloned descriptor before notifying the UI, even after refusal.
                if let Ok(mut slot) = worker.control.connection.lock() {
                    slot.take();
                }
                let _ = worker.tx.send(Event::End(result));
            })?;
        Ok(Self { control, events })
    }
    pub fn cancel(&self) {
        self.control.cancel();
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Worker {
    record: PathBuf,
    control: Arc<Control>,
    tx: Sender<Event>,
}
impl Worker {
    fn status(&self, text: &str) {
        let _ = self.tx.send(Event::Status(text.to_owned()));
    }

    fn ask(&self, text: String, deadline: Instant, pairing: bool) -> Result<()> {
        self.control.check()?;
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Event::Verify(Question {
                pairing,
                text,
                deadline,
                reply,
            }))
            .map_err(|_| anyhow::anyhow!("界面已退出"))?;
        loop {
            self.control.check()?;
            let left = deadline.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "确认超时");
            // The peer must wait for our decision. A closed socket cancels
            // the question even when the UI was left unattended.
            if !pairing {
                let guard = self
                    .control
                    .connection
                    .lock()
                    .map_err(|_| anyhow::anyhow!("连接已结束"))?;
                let socket = guard.as_ref().context("连接已结束")?;
                socket.set_read_timeout(Some(Duration::from_millis(15)))?;
                match socket.peek(&mut [0; 1]) {
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) => {}
                    _ => bail!("对端已结束等待"),
                }
            }
            match rx.recv_timeout(left.min(Duration::from_millis(100))) {
                Ok(true) if Instant::now() < deadline => return self.control.check(),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => bail!("已拒绝"),
            }
        }
    }

    fn listen(&self, listener: TcpListener, operation: Operation) -> Result<()> {
        loop {
            self.control.check()?;
            self.tx
                .send(Event::Waiting(listener.local_addr()?.to_string()))
                .map_err(|_| anyhow::anyhow!("界面已退出"))?;
            let stream = accept_until(&listener, Duration::from_secs(86400), || {
                self.control
                    .suspended
                    .lock()
                    .unwrap()
                    .take_if(|s| s.expired());
                self.control.check().is_err()
            })?;
            let result = self.run(stream, operation.clone());
            self.control.current_peer.lock().unwrap().take();
            if let Ok(mut slot) = self.control.connection.lock() {
                slot.take();
            }
            self.control.check()?;
            if let Err(e) = result {
                if !self.record.try_exists()? {
                    return Err(e);
                }
                self.status(&format!("{e:#}"));
            }
        }
    }

    fn pair(&self, stream: TcpStream, scope: &[u8], notice: &str) -> Result<Session> {
        let peer = stream.peer_addr()?.ip();
        {
            let mut slot = self
                .control
                .connection
                .lock()
                .map_err(|_| anyhow::anyhow!("会话已结束"))?;
            self.control.check()?;
            *slot = Some(stream.try_clone()?);
        }
        self.status("正在建立连接");
        // Only one initial prompt can be pending on the host. Other channels
        // can authenticate in parallel as soon as both sides have committed.
        let _guard = if self.record.try_exists()? {
            None
        } else {
            let lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(self.record.with_extension("enroll"))?;
            lock.try_lock().context("请先完成首次配对")?;
            Some(lock)
        };
        let s = Session::device(stream, false, scope, &self.record, |code, deadline| {
            self.ask(
                format!(
                    "来自 {peer}    ·    核对全部 8 组校验码
{code}
配对后记住此 Mac。{notice}"
                ),
                deadline,
                true,
            )
        })?;
        self.control.check()?;
        if scope != hub::PURPOSE {
            self.status("设备身份已验证");
        }
        Ok(s)
    }

    fn run(&self, stream: TcpStream, operation: Operation) -> Result<()> {
        match operation {
            #[cfg(all(test, unix))]
            Operation::TestPanel => bail!("仅在本机多通道测试中可用"),
            Operation::Project { .. }
            | Operation::RunWindow
            | Operation::ManageApp
            | Operation::FindApp
            | Operation::Desktop
            | Operation::AppWindow => bail!("请从设备连接启动项目"),
            Operation::Workspace(mode) => self.workspace(stream, mode),
            Operation::Performance => {
                let s = self.pair(
                    stream,
                    monitor::SCOPE,
                    "整机性能对 Mac 本地程序和 MCP 可见。",
                )?;
                monitor::transmit(s, || self.status("正在共享性能"))
            }
            #[cfg(windows)]
            Operation::Window { click, target } => {
                let access = if click { "允许单击" } else { "仅查看" };
                let s = self.pair(
                    stream,
                    window::scope(click),
                    &format!("选定窗口 · {access} · Mac 本机程序及 MCP 可截图，最长 10 分钟。"),
                )?;
                let ready = self.tx.clone();
                window::agent::present(
                    s,
                    &self.control.stopped,
                    click,
                    move || target.open(click),
                    move || {
                        let _ = ready.send(Event::Status(format!("共享中 · {access}")));
                    },
                )
            }
            Operation::Logs {
                folder,
                name,
                events,
            } => {
                let path = lab::member(&lab::root(&folder)?, &name, "log")?;
                let file = File::open(&path).context("无法打开日志")?;
                let (scope, notice) = logs::scope(events);
                let s = self.pair(stream, scope, notice)?;
                logs::stream(s, file, || self.status("正在共享新增日志"))
            }
            Operation::Receive { folder } => {
                let dir = lab::root(&folder)?;
                let mut s =
                    self.pair(stream, bundle::SCOPE, "自动校验并保存 ZIP，不解压或运行。")?;
                let offer = bundle::read_offer(&mut s)?;
                self.control.check()?;
                self.status("正在接收");
                let dest = bundle::store(s, &dir, offer, &self.control.stopped, |n| {
                    self.status(&format!("已接收 {n}%"))
                })?;
                let _ = self.tx.send(Event::Saved(dest));
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests;
