//! Windows resolves each task locally. Retain only bounded matches for this connection.
use super::*;
use serde_json::{Value, json};
#[cfg(windows)]
type Selection = device_window::Selection;
#[cfg(all(test, unix))]
type Selection = ();

struct App {
    id: String,
    title: String,
    exe: String,
    pid: u32,
    foreground: bool,
    selection: Selection,
}
impl App {
    fn matches(&self, q: &focus::Query) -> bool {
        let name = q.name.trim().to_lowercase();
        q.pid.is_none_or(|p| p == self.pid)
            && (self.title.to_lowercase().contains(&name)
                || self
                    .exe
                    .to_lowercase()
                    .strip_suffix(".exe")
                    .is_some_and(|base| base == name)
                || self.exe.eq_ignore_ascii_case(&name))
    }
    fn describe(&self) -> Value {
        json!({"candidate":self.id,"title":self.title.chars().take(80).collect::<String>(),
               "exe":self.exe.chars().take(64).collect::<String>(),"pid":self.pid,"foreground":self.foreground})
    }
}

fn applications() -> Result<Vec<App>> {
    #[cfg(windows)]
    {
        let mut out = Vec::new();
        for s in Selection::applications()? {
            let Ok((title, exe, pid, foreground)) = s.info() else {
                continue;
            };
            out.push(App {
                id: String::new(),
                title: title.into(),
                exe,
                pid,
                foreground,
                selection: s,
            });
        }
        Ok(out)
    }
    #[cfg(all(test, unix))]
    Ok(["示例 · 总览", "示例 · 进度"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| App {
            title: name.into(),
            exe: "DemoApp.exe".into(),
            pid: 5 + i as u32,
            foreground: i == 0,
            id: String::new(),
            selection: (),
        })
        .collect())
}

#[derive(Default)]
struct Matches {
    at: Option<Instant>,
    choices: Vec<App>,
    selected: Option<String>,
}
impl Matches {
    fn alive(&self) -> bool {
        self.at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(45))
    }
    fn resolve(&mut self, q: focus::Query) -> Result<Value> {
        q.validate()?;
        if let Some(id) = &q.candidate {
            ensure!(self.alive(), "候选已过期，请重新查找");
            ensure!(
                self.choices.iter().any(|a| &a.id == id && a.matches(&q)),
                "候选和应用不匹配"
            );
        } else {
            let mut items = applications()?;
            items.retain(|a| a.matches(&q));
            return self.choose(items);
        }
        self.select(q.candidate.as_deref())
    }
    fn choose(&mut self, mut items: Vec<App>) -> Result<Value> {
        let count = items.len();
        items.truncate(5);
        for a in &mut items {
            a.id = window::identifier()?;
        }
        *self = Self {
            at: Some(Instant::now()),
            choices: items,
            selected: None,
        };
        if count != 1 {
            return Ok(json!({"state":if count==0 {"notFound"} else {"ambiguous"},
                    "count":count,"matches":self.choices.iter().map(App::describe).collect::<Vec<_>>() }));
        }
        self.select(None)
    }
    fn select(&mut self, id: Option<&str>) -> Result<Value> {
        let app = self
            .choices
            .iter()
            .find(|a| id.is_none_or(|id| id == a.id))
            .context("未找到应用")?;
        self.selected = Some(app.id.clone());
        Ok(json!({"state":"matched","appId":app.id,"application":app.describe()}))
    }
    fn take(&mut self, id: &str) -> Result<App> {
        ensure!(
            self.alive() && self.selected.as_deref() == Some(id),
            "应用已变化，请重新查找"
        );
        let list = std::mem::take(self);
        list.choices
            .into_iter()
            .find(|a| a.id == id)
            .context("应用已变化")
    }
}
#[derive(Clone, Default)]
pub(super) struct Targets {
    menu: Arc<Mutex<Matches>>,
    search: Arc<Mutex<Matches>>,
    attached: Arc<Mutex<Option<App>>>,
    previous: Arc<Mutex<Option<App>>>,
    resume: Arc<Mutex<Option<App>>>,
}
impl Targets {
    pub(super) fn suspended(&self) -> Self {
        let next = Self::default();
        *next.resume.lock().unwrap() = self
            .previous
            .lock()
            .unwrap()
            .take()
            .or_else(|| self.resume.lock().unwrap().take());
        next
    }
    pub(super) fn find(&self, mut s: Session) -> Result<()> {
        let request = s.recv()?;
        if request == b"list" {
            let mut choices = applications()?;
            let count = choices.len();
            choices.truncate(64);
            let mut rows = Vec::new();
            for a in &mut choices {
                a.id = window::identifier()?;
                rows.push(a.describe());
            }
            let data = serde_json::to_vec(&json!({"count":count,"windows":rows}))?;
            *self.menu.lock().unwrap() = Matches {
                choices,
                at: Some(Instant::now()),
                selected: None,
            };
            s.send(&(data.len() as u32).to_be_bytes())?;
            for block in data.chunks(MAX_REPORT) {
                s.send(block)?;
            }
            return Ok(());
        }
        let q: focus::Query = serde_json::from_slice(&request)?;
        q.validate()?;
        // Enumeration does not invalidate an already selected target or an AI search.
        let mut menu = self.menu.lock().unwrap();
        let mut search = self.search.lock().unwrap();
        let result = if let Some(key) = &q.candidate
            && menu.alive()
            && let Some(index) = menu
                .choices
                .iter()
                .position(|a| a.id == *key && a.matches(&q))
        {
            let app = menu.choices.remove(index);
            search.choose(vec![app])
        } else {
            search.resolve(q)
        }
        .unwrap_or_else(|e| json!({"error":e.to_string()}));
        let data = serde_json::to_vec(&result)?;
        ensure!(data.len() <= MAX_REPORT, "匹配内容过多，请缩小范围");
        s.send(&data)
    }
    pub(super) fn open(
        &self,
        mut s: Session,
        stop: &Arc<AtomicBool>,
        tx: &Sender<Event>,
        notify: impl FnOnce() + Send + 'static,
    ) -> Result<()> {
        let id = String::from_utf8(s.recv()?)?;
        let saved = self.resume.lock().unwrap().take_if(|app| app.id == id);
        #[cfg(windows)]
        let restoring = saved.is_some();
        let app = match saved {
            Some(app) => app,
            None => self.search.lock().unwrap().take(&id)?,
        };
        self.resume.lock().unwrap().take();
        self.previous.lock().unwrap().take();
        ensure!(!stop.load(Ordering::Acquire), "连接已结束");
        let attached = self.attached.clone();
        let lease = id.clone();
        let session_stop = stop.clone();
        #[cfg(windows)]
        {
            let tx = tx.clone();
            let result = window::agent::present(
                s,
                stop,
                true,
                move || {
                    let w = if restoring {
                        app.selection.resume_foreground()?
                    } else {
                        app.selection.attach()?
                    };
                    tx.send(Event::AppSelected(app.selection.clone()))
                        .map_err(|_| anyhow::anyhow!("设备端已退出"))?;
                    let mut slot = attached.lock().unwrap();
                    ensure!(!session_stop.load(Ordering::Acquire), "已断开");
                    *slot = Some(app);
                    Ok(w)
                },
                notify,
            );
            *self.previous.lock().unwrap() =
                self.attached.lock().unwrap().take_if(|a| a.id == lease);
            result
        }
        #[cfg(all(test, unix))]
        {
            let _ = tx;
            let () = app.selection;
            let result = window::agent::present(
                s,
                stop,
                true,
                move || {
                    let mut slot = attached.lock().unwrap();
                    ensure!(!session_stop.load(Ordering::Acquire), "已断开");
                    *slot = Some(app);
                    Ok(window::agent::tests::Panel::default())
                },
                notify,
            );
            *self.previous.lock().unwrap() =
                self.attached.lock().unwrap().take_if(|a| a.id == lease);
            result
        }
    }
}

impl Targets {
    pub(super) fn manage(
        &self,
        mut s: Session,
        stop: &Arc<AtomicBool>,
        tx: &Sender<Event>,
    ) -> Result<()> {
        let cmd: focus::Command = serde_json::from_slice(&s.recv()?)?;
        let result = self
            .change(cmd, stop)
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        #[cfg(windows)]
        if matches!(result["state"].as_str(), Some("windowClosed" | "exited")) {
            let _ = tx.send(Event::AppClosed);
        }
        #[cfg(all(test, unix))]
        let _ = tx;
        let data = serde_json::to_vec(&result)?;
        ensure!(data.len() <= MAX_REPORT, "应用信息过长");
        s.send(&data)
    }
    fn change(&self, cmd: focus::Command, stop: &AtomicBool) -> Result<Value> {
        cmd.validate()?;
        ensure!(!stop.load(Ordering::Acquire), "已断开");
        match cmd {
            focus::Command::Open { name } => self.start(&name, stop),
            focus::Command::Close { app_id } => {
                let mut current = self.attached.lock().unwrap();
                ensure!(
                    current.as_ref().is_some_and(|a| a.id == app_id),
                    "应用标识已失效，请重新接入"
                );
                let app = current.take().unwrap();
                #[cfg(windows)]
                let state = app
                    .selection
                    .request_close(|| !stop.load(Ordering::Acquire))?;
                #[cfg(all(test, unix))]
                let state = "exited";
                Ok(json!({"state":state,"pid":app.pid,"exe":app.exe}))
            }
        }
    }
    fn start(&self, name: &str, stop: &AtomicBool) -> Result<Value> {
        let name = name.to_lowercase();
        let (label, exe) = match name.as_str() {
            "vscode" | "vs code" | "visual studio code" | "code.exe" => {
                ("visual studio code", "code.exe")
            }
            "示例" | "demoapp" | "demoapp.exe" => ("示例", "demoapp.exe"),
            _ => (name.as_str(), name.as_str()),
        };
        #[cfg(windows)]
        let program = device_window::Program::lookup(label)?;
        #[cfg(all(test, unix))]
        let _ = (label, stop);
        let matching = || -> Result<Vec<App>> {
            Ok(applications()?
                .into_iter()
                .filter(|a| {
                    #[cfg(windows)]
                    if let Some(program) = &program {
                        return program.exe().is_ok_and(|n| n.eq_ignore_ascii_case(&a.exe))
                            && program.matches(&a.selection);
                    }
                    let actual = a.exe.to_lowercase();
                    actual == exe
                        || actual.strip_suffix(".exe") == Some(exe)
                        || a.title.to_lowercase() == name
                })
                .collect())
        };
        let hits = matching()?;
        let mut launched = None::<u32>;
        #[cfg(windows)]
        let hits = if hits.is_empty()
            && let Some(program) = &program
        {
            let pid = program.launch(|| !stop.load(Ordering::Acquire))?;
            launched = Some(pid);
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                ensure!(!stop.load(Ordering::Acquire), "已断开");
                thread::sleep(Duration::from_millis(150));
                let found = matching()?;
                if !found.is_empty() {
                    break found;
                }
                if Instant::now() >= end {
                    return Ok(json!({"state":"started","pid":pid,"exe":program.exe()?}));
                }
            }
        } else {
            hits
        };
        #[cfg(all(test, unix))]
        let hits = if label == "visual studio code" {
            launched = Some(77);
            vec![App {
                id: String::new(),
                title: "Visual Studio Code".into(),
                exe: "Code.exe".into(),
                pid: 77,
                foreground: true,
                selection: (),
            }]
        } else {
            hits
        };
        let mut result = self.search.lock().unwrap().choose(hits)?;
        result["launched"] = json!(launched.is_some());
        if let Some(exe) = result["matches"]
            .as_array()
            .and_then(|a| a.first())
            .map(|a| a["exe"].clone())
        {
            result["focusName"] = exe;
        }
        Ok(result)
    }
}
