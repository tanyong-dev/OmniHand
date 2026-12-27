use super::*;
use serde_json::{Value, json};
use std::{
    io::{Seek, SeekFrom},
    path::Path,
    process::{Child, Stdio},
};
mod package;

#[derive(Default, Clone)]
pub(super) struct Runs {
    state: Arc<Mutex<State>>,
}
#[derive(Default)]
struct State {
    upload: Option<PathBuf>,
    current: Option<Arc<Run>>,
    job: Option<thread::JoinHandle<()>>,
    closed: bool,
    expires: Option<Instant>,
}
struct Run {
    id: String,
    name: String,
    stop: AtomicBool,
    data: Mutex<Info>,
    window: Mutex<Option<Arc<AtomicBool>>>,
    deadline: Mutex<Option<Instant>>,
}
#[derive(Default)]
struct Info {
    phase: &'static str,
    digest: String,
    pid: Option<u32>,
    exit: Option<i32>,
    output: String,
    error: String,
    cleanup: String,
}
impl Run {
    fn check(&self) -> Result<()> {
        ensure!(!self.stop.load(Ordering::Acquire), "任务已取消");
        Ok(())
    }
    fn report(&self) -> Value {
        let data = self.data.lock().unwrap();
        let mut value = json!({"app":self.name,"runId":self.id,"state":data.phase,"sha256":data.digest,"pid":data.pid,
            "exitCode":data.exit,"output":data.output,"failure":data.error,"cleanupWarning":data.cleanup});
        // Lossy decoding and JSON escaping can expand the tail well beyond
        // the underlying byte limit. Keep the latest complete characters.
        let mut tail = data.output.as_str();
        while !tail.is_empty() && value.to_string().len() > MAX_REPORT {
            tail = &tail[tail.ceil_char_boundary(tail.len().min(256))..];
            value["output"] = json!(tail);
        }
        value
    }
    fn update(&self, file: &mut File) -> Result<()> {
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(1500)))?;
        let mut buf = Vec::new();
        file.take(1500).read_to_end(&mut buf)?;
        let lines = String::from_utf8_lossy(&buf)
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect::<String>();
        self.data.lock().unwrap().output = lines;
        Ok(())
    }
    fn execute(&self, build: package::Build, tx: &Sender<Event>) -> Result<()> {
        let mut stage = package::Stage::new(&build.root)?;
        let result = self.execute_in(build, &stage, tx);
        if let Some(window) = self.window.lock().unwrap().take() {
            window.store(true, Ordering::Release);
        }
        if let Err(e) = stage.clean() {
            let folder = stage.0.file_name().unwrap_or_default().to_string_lossy();
            self.data.lock().unwrap().cleanup =
                format!("未能清理 {folder}，请检查文件占用 ({:?})", e.kind());
        }
        let mut d = self.data.lock().unwrap();
        let exit = result?;
        d.pid = None;
        d.phase = if self.stop.load(Ordering::Acquire) {
            "stopped"
        } else if exit.success() {
            "exited"
        } else {
            "failed"
        };
        d.exit = exit.code();
        Ok(())
    }
    fn execute_in(
        &self,
        build: package::Build,
        stage: &package::Stage,
        tx: &Sender<Event>,
    ) -> Result<std::process::ExitStatus> {
        let exe = build.deploy(self, &stage.0)?;
        let log = stage.0.join("output.log");
        let out = std::fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&log)?;
        let mut reader = File::open(&log)?;
        self.check()?;
        let mut child = launch(&exe, out)?;
        {
            let mut d = self.data.lock().unwrap();
            d.pid = Some(child.id());
            d.phase = "running";
        }
        let _ = tx.send(Event::RunState(format!(
            "运行中  ·  {}  ·  PID {}",
            self.name,
            child.id()
        )));
        let result = loop {
            if self
                .deadline
                .lock()
                .unwrap()
                .is_some_and(|t| Instant::now() >= t)
            {
                self.stop.store(true, Ordering::Release);
            }
            if self.stop.load(Ordering::Acquire) {
                let _ = child.kill();
                break child.wait();
            }
            match child.try_wait() {
                Ok(Some(exit)) => break Ok(exit),
                Ok(None) => (),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(e);
                }
            }
            let _ = self.update(&mut reader);
            thread::sleep(Duration::from_millis(100));
        };
        let _ = self.update(&mut reader);
        let mut d = self.data.lock().unwrap();
        d.pid = None;
        d.phase = "cleaning";
        Ok(result?)
    }
}

#[cfg(windows)]
fn launch(exe: &Path, out: File) -> Result<Child> {
    // Only the entry point resolved from a locally registered portable build.
    // Require a GUI image. Normal process creation does not request elevation.
    let mut header = File::open(exe)?;
    let mut mz = [0; 64];
    header.read_exact(&mut mz)?;
    ensure!(mz.starts_with(b"MZ"), "无效的 Windows 程序");
    let offset = u32::from_le_bytes(mz[60..64].try_into()?) as u64;
    header.seek(SeekFrom::Start(offset))?;
    let mut pe = [0; 94];
    header.read_exact(&mut pe)?;
    ensure!(
        pe.starts_with(b"PE\0\0") && u16::from_le_bytes([pe[92], pe[93]]) == 2,
        "仅支持 Windows 图形测试程序"
    );
    std::process::Command::new(exe)
        .current_dir(exe.parent().context("测试目录不存在")?)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()
        .context("无法启动测试应用，请使用普通用户可运行的便携版")
}

#[cfg(all(test, unix))]
fn launch(exe: &Path, out: File) -> Result<Child> {
    // Never execute input from an integration test archive.
    ensure!(std::fs::read(exe)? == b"panel fixture", "无效测试程序");
    Ok(std::process::Command::new(std::env::current_exe()?)
        .args(["--ignored", "--nocapture", "project_child_fixture"])
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()?)
}
#[cfg(all(test, unix))]
#[test]
#[ignore = "started only by the loopback project integration test"]
fn project_child_fixture() {
    println!("test scene ready");
    io::stdout().flush().unwrap();
    thread::sleep(Duration::from_secs(30));
}

impl Runs {
    pub(super) fn uploaded(&self, path: PathBuf) {
        self.state.lock().unwrap().upload = Some(path)
    }
    pub(super) fn suspend(&self) {
        let mut state = self.state.lock().unwrap();
        state.upload = None;
        state.expires = Some(Instant::now() + Duration::from_secs(600));
        if let Some(run) = &state.current {
            if run.data.lock().unwrap().phase == "preparing" {
                run.stop.store(true, Ordering::Release);
            }
            *run.deadline.lock().unwrap() = state.expires;
        }
    }
    pub(super) fn resume(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.expires.is_none_or(|t| Instant::now() >= t) {
            return false;
        }
        state.expires = None;
        if let Some(run) = &state.current {
            *run.deadline.lock().unwrap() = None;
        }
        true
    }
    pub(super) fn cancel(&self) {
        let mut s = self.state.lock().unwrap();
        s.closed = true;
        if let Some(run) = &s.current {
            run.stop.store(true, Ordering::Release);
        }
    }
    pub(super) fn finish(&self) {
        let job = self.state.lock().unwrap().job.take();
        if let Some(j) = job {
            let _ = j.join();
        }
    }
    fn command(&self, cmd: project::Command, folder: &str, tx: &Sender<Event>) -> Result<Value> {
        let mut state = self.state.lock().unwrap();
        ensure!(!state.closed, "设备已断开");
        let pin = match &cmd {
            project::Command::RunPinned { sha256, .. } => Some(sha256.clone()),
            _ => None,
        };
        match cmd {
            project::Command::Apps => {
                let builds = package::catalog(folder, state.upload.clone())?;
                Ok(
                    json!({"apps":builds.iter().map(|(name,b)|b.describe(name)).collect::<Vec<_>>() }),
                )
            }
            project::Command::Run { app } | project::Command::RunPinned { app, .. } => {
                ensure!(
                    state.job.as_ref().is_none_or(|j| j.is_finished()),
                    "请先结束当前测试任务"
                );
                let mut build = package::catalog(folder, state.upload.clone())?
                    .remove(&app)
                    .context("找不到已登记的测试版本")?;
                if let Some(expected) = pin {
                    build.pin(expected)?;
                }
                let r = Arc::new(Run {
                    id: window::identifier()?,
                    name: app,
                    stop: AtomicBool::new(false),
                    window: Mutex::default(),
                    deadline: Mutex::default(),
                    data: Mutex::new(Info {
                        phase: "preparing",
                        ..Default::default()
                    }),
                });
                let run = r.clone();
                let tx = tx.clone();
                state.job = Some(thread::Builder::new().name("test-run".into()).spawn(
                    move || {
                        let _ = tx.send(Event::RunState(format!("准备中  ·  {}", run.name)));
                        if let Err(e) = run.execute(build, &tx) {
                            let mut d = run.data.lock().unwrap();
                            d.phase = if run.stop.load(Ordering::Acquire) {
                                "stopped"
                            } else {
                                "failed"
                            };
                            d.error = e.to_string().chars().take(180).collect();
                            d.pid = None;
                        }
                        let data = run.data.lock().unwrap();
                        let text = if !data.cleanup.is_empty() {
                            data.cleanup.clone()
                        } else if data.phase == "failed" {
                            format!("测试失败  ·  {}", run.name)
                        } else {
                            format!("测试结束  ·  {}", run.name)
                        };
                        let _ = tx.send(Event::RunState(text));
                    },
                )?);
                state.current = Some(r.clone());
                Ok(r.report())
            }
            project::Command::Status => Ok(state
                .current
                .as_ref()
                .map(|r| r.report())
                .unwrap_or_else(|| json!({"state":"idle"}))),
            project::Command::Stop { run } => {
                let r = state
                    .current
                    .as_ref()
                    .filter(|r| r.id == run)
                    .context("任务已变更")?;
                r.stop.store(true, Ordering::Release);
                Ok(json!({"runId":run,"stopRequested":true}))
            }
        }
    }
    pub(super) fn handle(
        &self,
        mut session: Session,
        folder: &str,
        tx: &Sender<Event>,
    ) -> Result<()> {
        let cmd = serde_json::from_slice(&session.recv()?)?;
        let v = self
            .command(cmd, folder, tx)
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        let data = serde_json::to_vec(&v)?;
        if data.len() > MAX_REPORT {
            return session.send(r#"{"error":"结果过大，请减少目录内的测试包数量"}"#.as_bytes());
        }
        session.send(&data)
    }
    pub(super) fn window(
        &self,
        mut session: Session,
        stop: &Arc<AtomicBool>,
        notify: impl FnOnce() + Send + 'static,
    ) -> Result<()> {
        let id = String::from_utf8(session.recv()?)?;
        let r = self
            .state
            .lock()
            .unwrap()
            .current
            .clone()
            .filter(|r| r.id == id)
            .context("任务已变更")?;
        *r.window.lock().unwrap() = Some(stop.clone());
        let abort = stop.clone();
        window::agent::present(
            session,
            stop,
            true,
            move || {
                let end = Instant::now() + Duration::from_secs(75);
                while Instant::now() < end && !abort.load(Ordering::Acquire) {
                    r.check()?;
                    let (pid, phase) = {
                        let d = r.data.lock().unwrap();
                        (d.pid, d.phase)
                    };
                    if let Some(_pid) = pid {
                        #[cfg(windows)]
                        if let Ok(win) = device_window::Window::for_test_process(_pid) {
                            return Ok(win);
                        }
                        #[cfg(all(test, unix))]
                        return Ok(window::agent::tests::Panel::default());
                    }
                    ensure!(matches!(phase, "preparing" | "running"), "测试程序已结束");
                    thread::sleep(Duration::from_millis(200));
                }
                bail!("测试窗口未就绪，请检查程序状态和前台窗口")
            },
            notify,
        )
    }
}

// Run only from project_smoke.ps1 in a fresh, temporary interactive workspace.
#[cfg(all(windows, test))]
#[test]
#[ignore = "isolated Windows test panel on loopback"]
fn project_win_fixture() -> Result<()> {
    let folder = std::env::current_dir()?.join("builds");
    let folder = folder.to_str().context("项目路径无效")?;
    let (tx, _rx) = mpsc::channel();
    let runs = Runs::default();
    let result = (|| -> Result<()> {
        let v = runs.command(
            project::Command::Run {
                app: "panel.zip".into(),
            },
            folder,
            &tx,
        )?;
        let id = v["runId"].as_str().unwrap().to_owned();
        let (host, mac) = crate::pairing::tests::sockets();
        let manager = runs.clone();
        let worker = thread::spawn(move || -> Result<()> {
            let s = Session::scoped(host, false, project::WINDOW, |_, _| Ok(()))?;
            manager.window(s, &Arc::new(AtomicBool::new(false)), || {})
        });
        let mut client = Session::scoped(mac, true, project::WINDOW, |_, _| Ok(()))?;
        client.send(id.as_bytes())?;
        client.send(b"window.start")?;
        client.until = Instant::now() + Duration::from_secs(13);
        ensure!(
            client.recv()? == b"window.ready",
            "no foreground test window"
        );
        let status = runs.command(project::Command::Status, folder, &tx)?;
        ensure!(
            status["state"] == "running"
                && status["sha256"].as_str().is_some_and(|s| s.len() == 64),
            "not running"
        );
        println!("PASS ZIP launch and process binding, pid {}", status["pid"]);
        window::verify_fixture(client)?;
        runs.command(project::Command::Stop { run: id }, folder, &tx)?;
        runs.finish();
        let status = runs.command(project::Command::Status, folder, &tx)?;
        ensure!(
            status["state"] == "stopped"
                && status["output"]
                    .as_str()
                    .is_some_and(|v| v.contains("button received")),
            "missing stop or output {status}"
        );
        let output = status["output"].as_str().unwrap();
        for msg in ["double", "right", "wheel", "drag", "text", "key"] {
            ensure!(
                output.contains(&format!("probe {msg}")),
                "missing {msg}: {output}"
            );
            println!("PASS probe received {msg}");
        }
        let _ = worker.join();
        println!("PASS captured output and stopped test process");
        Ok(())
    })();
    runs.cancel();
    runs.finish();
    result?;
    ensure!(
        std::fs::read_dir(folder)?.count() == 1,
        "run directory not removed"
    );
    println!("PASS run workspace cleanup");
    Ok(())
}

#[cfg(test)]
#[test]
fn expanded_output_still_fits_status_frame() {
    let run = Run {
        id: "a".repeat(24),
        name: "b".repeat(150),
        stop: AtomicBool::new(false),
        data: Mutex::new(Info {
            output: format!("{}最后一行", "�".repeat(1500)),
            ..Default::default()
        }),
        window: Mutex::default(),
        deadline: Mutex::default(),
    };
    let report = run.report();
    assert!(report.to_string().len() <= MAX_REPORT);
    assert!(report["output"].as_str().unwrap().ends_with("最后一行"));
}
