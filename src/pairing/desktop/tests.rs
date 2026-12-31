use super::*;
struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(window::identifier().unwrap());
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn start(&self, op: Operation) -> (Job, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let job = Job::spawn(listener, op, self.0.join("host")).unwrap();
        let Event::Waiting(addr) = next(&job) else {
            panic!("no listener")
        };
        (job, addr)
    }
    fn connect(&self, addr: &str, scope: &[u8], first: Option<(&Job, bool)>) -> Result<Session> {
        assert!(addr.starts_with("127.0.0.1:"));
        Session::device(
            TcpStream::connect(addr)?,
            true,
            scope,
            &self.0.join("mac"),
            |code, _| {
                let (job, yes) = first.expect("unexpected second prompt");
                let q = question(job);
                assert_eq!(q.text.lines().nth(1), Some(code));
                q.answer(yes);
                Ok(())
            },
        )
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn next(job: &Job) -> Event {
    job.events.recv_timeout(Duration::from_secs(4)).unwrap()
}
fn question(job: &Job) -> Question {
    loop {
        match next(job) {
            Event::Verify(q) => return q,
            Event::Status(_) => (),
            _ => panic!("missing consent request"),
        }
    }
}
fn ended(job: &Job) -> Result<()> {
    loop {
        match next(job) {
            Event::End(r) => return r,
            Event::Verify(_) => panic!("unexpected prompt"),
            _ => (),
        }
    }
}

#[test]
fn cancel_wait_and_stalled_handshake() {
    let lab = Lab::new();
    assert!(Job::start("0.0.0.0:47321", Operation::Performance, lab.0.join("host")).is_err());
    for connected in [false, true] {
        let (job, addr) = lab.start(Operation::Performance);
        let _socket = connected.then(|| TcpStream::connect(&addr).unwrap());
        if connected {
            assert!(matches!(next(&job), Event::Status(_)));
        }
        job.cancel();
        assert!(ended(&job).is_err());
        assert!(TcpStream::connect(addr).is_err());
    }
}
#[test]
fn refused_pair_is_not_remembered() {
    let lab = Lab::new();
    let (job, addr) = lab.start(Operation::Performance);
    assert!(
        lab.connect(&addr, monitor::SCOPE, Some((&job, false)))
            .is_err()
    );
    assert!(ended(&job).is_err());
    assert!(!lab.0.join("host").exists() && !lab.0.join("mac").exists());
}
#[test]
fn reconnect_and_change_scope_with_one_approval() {
    let lab = Lab::new();
    let (job, addr) = lab.start(Operation::Performance);
    for first in [Some((&job, true)), None] {
        let mut s = lab.connect(&addr, monitor::SCOPE, first).unwrap();
        s.send(b"monitor.start").unwrap();
        DeviceInfo::read(s.recv().unwrap().as_slice()).unwrap();
    }
    job.cancel();
    assert!(ended(&job).is_err());
    assert!(TcpStream::connect(addr).is_err());
    let mut input = File::create(lab.0.join("test.log")).unwrap();
    input.write_all(b"before\n").unwrap();
    let (logs_job, logs_addr) = lab.start(Operation::Logs {
        folder: lab.0.to_str().unwrap().into(),
        name: "test.log".into(),
        events: false,
    });
    let mut client = lab.connect(&logs_addr, logs::scope(false).0, None).unwrap();
    client.send(b"start").unwrap();
    assert_eq!(client.recv().unwrap(), b"ready");
    input.write_all(b"after\n").unwrap();
    client.send(b"next").unwrap();
    assert_eq!(client.recv().unwrap(), b"after\n");
    logs_job.cancel();
    assert!(ended(&logs_job).is_err());
    assert!(client.recv().is_err());
    let (new_job, new_addr) = lab.start(Operation::Performance);
    let mut session = lab.connect(&new_addr, monitor::SCOPE, None).unwrap();
    session.send(b"monitor.start").unwrap();
    DeviceInfo::read(session.recv().unwrap().as_slice()).unwrap();
    session.send(b"monitor.next").unwrap();
    assert!(
        crate::metrics::Sample::parse(&session.recv().unwrap())
            .unwrap()
            .total_bytes
            > 0
    );
    new_job.cancel();
    assert!(ended(&new_job).is_err());
}
#[test]
fn trusted_zip_still_requires_integrity() {
    use sha2::{Digest, Sha256};
    let lab = Lab::new();
    let (job, addr) = lab.start(Operation::Receive {
        folder: lab.0.to_str().unwrap().into(),
    });
    let bytes = b"PK\x03\x04Synthetic ZIP test data";
    for bad in [true, false] {
        let mut peer = lab
            .connect(&addr, bundle::SCOPE, bad.then_some((&job, true)))
            .unwrap();
        let hash = if bad {
            "0".repeat(64)
        } else {
            Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let offer = serde_json::json!({"bytes":bytes.len(),"sha256":hash});
        peer.send(&serde_json::to_vec(&offer).unwrap()).unwrap();
        assert_eq!(peer.recv().unwrap(), b"accept");
        peer.send(bytes).unwrap();
        if bad {
            assert!(peer.recv().is_err());
            continue;
        }
        assert_eq!(peer.recv().unwrap(), b"verified");
        peer.send(b"finish").unwrap();
        assert_eq!(peer.recv().unwrap(), b"saved");
    }
    loop {
        match next(&job) {
            Event::Verify(_) => panic!("unexpected zip approval"),
            Event::Saved(p) => {
                assert_eq!(std::fs::read(p).unwrap(), bytes);
                break;
            }
            _ => (),
        }
    }
    assert_eq!(
        lab.0
            .read_dir()
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().is_dir())
            .count(),
        1
    );
    job.cancel();
    assert!(ended(&job).is_err());
}
#[test]
fn unknown_peer_scope_change_and_revocation_fail_closed() {
    let lab = Lab::new();
    let stranger = Lab::new();
    let (job, addr) = lab.start(Operation::Performance);
    drop(
        lab.connect(&addr, monitor::SCOPE, Some((&job, true)))
            .unwrap(),
    );
    assert!(stranger.connect(&addr, monitor::SCOPE, None).is_err());
    assert!(lab.connect(&addr, window::scope(true), None).is_err());
    drop(lab.connect(&addr, monitor::SCOPE, None).unwrap());
    job.cancel();
    assert!(ended(&job).is_err());
    trust::forget(&lab.0.join("host")).unwrap();
    let (job, addr) = lab.start(Operation::Performance);
    assert!(lab.connect(&addr, monitor::SCOPE, None).is_err());
    assert!(ended(&job).is_err());
    assert!(!lab.0.join("host").exists());
}
// Launched only by desktop_smoke.ps1 against the test dialog on this host.
#[cfg(windows)]
#[test]
#[ignore = "isolated local GUI fixture only"]
fn loopback_controller() {
    let port = std::env::var("LAB_FIXTURE_PORT")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let connect = || {
        Session::device(
            TcpStream::connect(("127.0.0.1", port)).unwrap(),
            true,
            hub::PURPOSE,
            std::path::Path::new("fixture-pin"),
            |code, _| {
                std::fs::write("fixture-code.txt", code)?;
                Ok(())
            },
        )
        .unwrap()
    };
    let mut client = connect();
    let session_id = window::identifier().unwrap();
    client
        .send(format!("connect-ssh:{session_id}").as_bytes())
        .unwrap();
    let full = std::path::Path::new("full-test").exists();
    if !full {
        assert_eq!(client.recv().unwrap(), b"ask-ssh");
        check_perf(&mut client);
        drop(client);
        client = connect();
        client
            .send(format!("resume-ssh:{session_id}").as_bytes())
            .unwrap();
        assert_eq!(client.recv().unwrap(), b"ask-ssh");
        check_perf(&mut client);
        println!("PASS paired approval resumed on replacement transport");
        send_frame(&mut client, 0, 5, b"end");
        assert!(client.recv().is_err());
        std::fs::write("first-ok.txt", "OK").unwrap();
        drop(client);
        client = connect();
        client.send(b"connect-ssh").unwrap();
        assert_eq!(client.recv().unwrap(), b"pending");
        assert_eq!(client.recv().unwrap(), b"ask-ssh");
    } else {
        assert_eq!(client.recv().unwrap(), b"full-ssh");
        drop(client);
        client = connect();
        client.send(b"resume-ssh").unwrap();
        assert_eq!(client.recv().unwrap(), b"full-ssh");
    }
    check_perf(&mut client);
    send_frame(&mut client, 2, 1, logs::scope(false).0);
    let (id, kind, _) = frame(&mut client);
    assert_eq!((id, kind), (2, 6));
    if std::path::Path::new("Applications/OmniHand launch probe.lnk").is_file() {
        assert_eq!(frame(&mut client), (2, 4, vec![]));
        check_lifecycle(&mut client);
        if std::path::Path::new("stage-browser.ps1").is_file() {
            check_extensions(&mut client);
        }
    } else if std::path::Path::new("focus-probe.exe").is_file() {
        assert_eq!(frame(&mut client), (2, 4, vec![]));
        check_focus(&mut client);
    }
    std::fs::write(if full { "full-ok.txt" } else { "sample-ok.txt" }, "OK").unwrap();
    // A missing target must not end the whole connection.
    while let Ok(v) = client.recv() {
        assert_eq!(&v[..5], &[0, 0, 0, 2, 4]);
    }
}

#[cfg(windows)]
fn check_extensions(s: &mut Session) {
    use serde_json::{Value, json};
    let mut id = 20;
    let mut call = |op: &str| {
        id += 1;
        send_frame(s, id, 1, extensions::SCOPE);
        assert_eq!(frame(s), (id, 2, vec![]));
        let mut req = json!({"op":op});
        if op != "list" && op != "capabilities" {
            req["id"] = json!("device-lab.browser");
        }
        if op == "call" {
            req["tool"] = json!("browser_probe");
        }
        send_frame(s, id, 3, &serde_json::to_vec(&req).unwrap());
        let (l, k, body) = frame(s);
        assert_eq!((l, k), (id, 3));
        assert_eq!(frame(s), (id, 4, vec![]));
        serde_json::from_slice::<Value>(&body).unwrap()
    };
    let caps = call("capabilities");
    assert_eq!(caps["extensions"][0]["state"], "available", "{caps}");
    assert_eq!(call("install")["state"], "disabled");
    assert!(call("call")["error"].is_string());
    assert_eq!(call("enable")["state"], "ready");
    let data = call("call");
    assert!(data["result"]["browsers"].is_array(), "{data}");
    println!("PASS browser probe {}", data["result"]);
    assert_eq!(call("disable")["state"], "disabled");
    assert!(call("call")["error"].is_string());
    assert_eq!(call("remove")["state"], "available");
    assert_eq!(call("list")["extensions"][0]["installed"], false);
    println!("PASS extension lifecycle");
}
#[cfg(windows)]
fn check_lifecycle(s: &mut Session) {
    use focus::Command;
    fn manage(s: &mut Session, id: u32, cmd: Command) -> serde_json::Value {
        send_frame(s, id, 1, focus::MANAGE);
        assert_eq!(frame(s), (id, 2, vec![]));
        send_frame(s, id, 3, &serde_json::to_vec(&cmd).unwrap());
        let (lane, kind, body) = frame(s);
        assert_eq!((lane, kind), (id, 3));
        let answer = serde_json::from_slice(&body).unwrap();
        assert_eq!(frame(s), (id, 4, vec![]));
        answer
    }
    let mut pid = None;
    for (seq, phase, expected) in [(3, "scene", "windowClosed"), (8, "launcher", "exited")] {
        let answer = manage(
            s,
            seq,
            Command::Open {
                name: "OmniHand launch probe".into(),
            },
        );
        assert_eq!(answer["state"], "matched", "{answer}");
        assert_eq!(answer["launched"], seq == 3);
        assert_eq!(
            answer["application"]["title"],
            format!("OmniHand probe - {phase}")
        );
        let current = answer["application"]["pid"].as_u64().unwrap();
        assert_eq!(*pid.get_or_insert(current), current);
        let app_id = answer["appId"].as_str().unwrap().to_string();
        let w = seq + 1;
        send_frame(s, w, 1, focus::WINDOW);
        assert_eq!(frame(s), (w, 2, vec![]));
        send_frame(s, w, 3, app_id.as_bytes());
        send_frame(s, w, 3, b"window.start");
        assert_eq!(frame(s), (w, 3, b"window.ready".to_vec()));
        let start = Instant::now();
        let mut transferred = 0;
        for _ in 0..5 {
            send_frame(s, w, 3, br#"{"Preview":{"edge":640,"region":null}}"#);
            let (lane, kind, data) = frame(s);
            assert_eq!((lane, kind), (w, 3));
            let response: serde_json::Value = serde_json::from_slice(&data).unwrap();
            let n = response["Jpeg"][1].as_u64().expect("no preview") as usize;
            assert!((4..=window::MAX_JPEG).contains(&n));
            let mut jpeg = Vec::new();
            while jpeg.len() < n {
                let (lane, kind, bytes) = frame(s);
                assert_eq!((lane, kind), (w, 3));
                jpeg.extend_from_slice(&bytes);
            }
            assert_eq!(jpeg.len(), n);
            assert!(jpeg.starts_with(&[255, 216]) && jpeg.ends_with(&[255, 217]));
            transferred += n;
        }
        println!(
            "PASS {phase} 5 JPEG frames in {:?}, {transferred} bytes",
            start.elapsed()
        );
        if phase == "scene" {
            let v = w + 1;
            let extended = std::path::Path::new("full-test").exists();
            let (edge, fps, frames) = if extended {
                (1280, 60, 120u64)
            } else {
                (960, 30, 12u64)
            };
            let mut first = None;
            let mut times = Vec::new();
            send_frame(s, v, 1, video::SCOPE);
            assert_eq!(frame(s), (v, 2, vec![]));
            send_frame(s, w, 3, br#""Video""#);
            let (lane, kind, data) = frame(s);
            assert_eq!((lane, kind), (w, 3));
            let ticket = serde_json::from_slice::<serde_json::Value>(&data).unwrap()["Ticket"]
                .as_str()
                .unwrap()
                .to_owned();
            send_frame(
                s,
                v,
                3,
                &serde_json::to_vec(&serde_json::json!({"ticket":ticket,"edge":edge,"fps":fps}))
                    .unwrap(),
            );
            let mut bytes = Vec::new();
            for index in 1..=frames {
                let (l, k, h) = frame(s);
                assert_eq!((l, k), (v, 3));
                let info: video::Frame = serde_json::from_slice(&h).unwrap();
                assert_eq!(info.seq, index);
                let start = bytes.len();
                while bytes.len() - start < info.size {
                    let (l, k, b) = frame(s);
                    assert_eq!((l, k), (v, 3));
                    bytes.extend_from_slice(&b);
                }
                assert_eq!(bytes.len() - start, info.size);
                first.get_or_insert_with(Instant::now);
                times.push(info.capture_us);
                if index == 1 || index == frames {
                    println!("video {}", String::from_utf8(h).unwrap());
                }
                send_frame(s, v, 3, &index.to_be_bytes());
            }
            assert!(
                bytes
                    .windows(4)
                    .any(|p| p[..3] == [0, 0, 1] && p[3] & 31 == 5)
            );
            times.sort();
            println!(
                "PASS throughput {:.2} fps capture_submit_p50={}us",
                (frames - 1) as f64 / first.unwrap().elapsed().as_secs_f64(),
                times[times.len() / 2]
            );
            std::fs::write(if extended { "scale.h264" } else { "probe.h264" }, bytes).unwrap();
            send_frame(s, v, 4, &[]);
            while frame(s) != (v, 4, vec![]) {}
            println!("PASS H264 stream");
        }
        let closed = manage(
            s,
            seq + 3,
            Command::Close {
                app_id: app_id.clone(),
            },
        );
        assert_eq!(closed["state"], expected, "{closed}");
        let repeated = manage(s, seq + 4, Command::Close { app_id });
        assert!(repeated["error"].is_string());
        send_frame(s, w, 4, &[]);
        assert_eq!(frame(s), (w, 4, vec![]));
        println!("PASS {phase} pid={current} {expected}, stale close rejected");
    }
}
#[cfg(windows)]
fn check_focus(s: &mut Session) {
    use serde_json::Value;
    use std::process::{Command, Stdio};
    let mut probe = Command::new(std::env::current_dir().unwrap().join("focus-probe.exe"))
        .args(["--ignored", "--exact", "follow::tests::child_panel"])
        .env("LAB_FOLLOW_FIXTURE", "OmniHand fixture - scene")
        .env("LAB_MINIMIZE_PROBE", "1")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pid = probe.id();
    for _ in 0..30 {
        if device_window::Selection::applications()
            .unwrap()
            .iter()
            .any(|w| {
                w.info()
                    .is_ok_and(|(t, _, p, _)| p == pid && t == "OmniHand fixture - scene")
            })
        {
            break;
        }
        thread::sleep(Duration::from_millis(80));
    }
    send_frame(s, 3, 1, focus::FIND);
    assert_eq!(frame(s), (3, 2, vec![]));
    send_frame(
        s,
        3,
        3,
        &serde_json::to_vec(&focus::Query {
            name: "FOCUS-probe".into(),
            pid: Some(pid),
            candidate: None,
        })
        .unwrap(),
    );
    let answer: Value = serde_json::from_slice(&frame(s).2).unwrap();
    assert_eq!(answer["application"]["pid"], pid);
    assert_eq!(answer["application"]["title"], "OmniHand fixture - scene");
    assert_eq!(frame(s), (3, 4, vec![]));
    send_frame(s, 4, 1, focus::WINDOW);
    assert_eq!(frame(s), (4, 2, vec![]));
    send_frame(s, 4, 3, answer["appId"].as_str().unwrap().as_bytes());
    send_frame(s, 4, 3, b"window.start");
    assert_eq!(frame(s), (4, 3, b"window.ready".to_vec()));
    send_frame(s, 4, 3, br#""Capture""#);
    let picture: Value = serde_json::from_slice(&frame(s).2).unwrap();
    let width = picture["Frame"][0]["width"].as_u64().unwrap();
    let mut left = picture["Frame"][1].as_u64().unwrap();
    assert!(width > 0 && left > 0);
    while left > 0 {
        let (id, k, b) = frame(s);
        assert!(id == 4 && k == 3 && !b.is_empty() && b.len() as u64 <= left);
        left -= b.len() as u64;
    }
    println!("PASS auto-selected and captured probe PID {pid} width {width}");
    send_frame(s, 4, 4, &[]);
    assert_eq!(frame(s), (4, 4, vec![]));
    probe.kill().unwrap();
    probe.wait().unwrap();
}
fn send_frame(s: &mut Session, id: u32, kind: u8, data: &[u8]) {
    let mut raw = id.to_be_bytes().to_vec();
    raw.push(kind);
    raw.extend(data);
    s.send(&raw).unwrap()
}
fn frame(s: &mut Session) -> (u32, u8, Vec<u8>) {
    let raw = s.recv().unwrap();
    (
        u32::from_be_bytes(raw[..4].try_into().unwrap()),
        raw[4],
        raw[5..].to_vec(),
    )
}
fn check_perf(s: &mut Session) {
    send_frame(s, 1, 1, monitor::SCOPE);
    assert_eq!(frame(s), (1, 2, vec![]));
    send_frame(s, 1, 3, b"monitor.start");
    DeviceInfo::read(frame(s).2.as_slice()).unwrap();
    send_frame(s, 1, 3, b"monitor.next");
    assert!(
        crate::metrics::Sample::parse(&frame(s).2)
            .unwrap()
            .total_bytes
            > 0
    );
}

// This fixture cannot bind a LAN address or read the user's pairing records.
#[cfg(unix)]
#[test]
#[ignore = "started by the Mac console harness on loopback"]
fn console_reconnect_fixture() {
    let lab = Lab::new();
    let ask = std::env::var_os("LAB_FIXTURE_ASK").is_some();
    let mode = if ask { Mode::Ask } else { Mode::Full };
    let (job, addr) = lab.start(Operation::Workspace(mode));
    std::fs::write(lab.0.join("sample.log"), b"").unwrap();
    if std::env::var_os("LAB_TEST_BUILDS").is_some() {
        let builds = lab.0.join("builds");
        std::fs::create_dir(&builds).unwrap();
        let sample = std::env::temp_dir().join("sample.zip");
        std::fs::copy(&sample, builds.join("local.zip")).unwrap();
        let bytes = std::fs::read(sample).unwrap();
        use sha2::Digest;
        let hash: String = sha2::Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        std::fs::write(builds.join("update.sha256"), hash).unwrap();
        std::fs::write(builds.join("wrong.sha256"), "0".repeat(64)).unwrap();
    }
    eprintln!("ready {addr}");
    let q = question(&job);
    let code = q.text.lines().nth(1).unwrap();
    eprintln!("校验码  {code}");
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), code);
    q.answer(true);
    let mut active = 0;
    let sessions = if std::env::var_os("LAB_PARALLEL").is_some() {
        1
    } else if std::env::var_os("LAB_TEST_BUILDS").is_some() {
        5
    } else {
        3
    };
    let mut approvals = 0;
    loop {
        match job.events.recv_timeout(Duration::from_secs(20)).unwrap() {
            Event::Verify(q) if ask => {
                approvals += 1;
                assert!(!q.pairing && approvals <= 3);
                eprintln!("approval {approvals}");
                line.clear();
                io::stdin().read_line(&mut line).unwrap();
                q.answer(line.trim() == "allow");
            }
            Event::Access(r) => match r.action {
                Action::Project => {
                    let folder = lab.0.join("builds");
                    assert!(r.grant(Operation::Project {
                        folder: folder.to_string_lossy().into_owned()
                    }));
                }
                Action::RunWindow => assert!(r.grant(Operation::RunWindow)),
                Action::FindApp => assert!(r.grant(Operation::FindApp)),
                Action::ManageApp => assert!(r.grant(Operation::ManageApp)),
                Action::Desktop => assert!(r.grant(Operation::Desktop)),
                Action::DesktopControl if !ask => assert!(r.grant(Operation::DesktopControl)),
                Action::DesktopControl => r.reject("请在 Windows 勾选「允许桌面控制」"),
                Action::AppWindow => assert!(r.grant(Operation::AppWindow)),
                Action::Performance => {
                    assert!(r.grant(Operation::Performance));
                }
                Action::Logs => {
                    assert!(r.grant(Operation::Logs {
                        folder: lab.0.to_string_lossy().into_owned(),
                        name: "sample.log".into(),
                        events: false
                    }));
                }
                Action::Zip => {
                    assert!(r.grant(Operation::Receive {
                        folder: lab.0.to_string_lossy().into_owned()
                    }));
                }
                Action::Click if std::env::var_os("LAB_EMPTY_TARGET").is_some() => {
                    r.reject("等待 Mac 指定应用")
                }
                Action::Click => assert!(r.grant(Operation::TestPanel)),
                _ => r.reject("请选择测试窗口"),
            },
            Event::Activity(Action::Performance, true, _) => {
                active += 1;
                if active == 1
                    && let Some(path) = std::env::var_os("LAB_TEST_DISCOVERY")
                {
                    let name = window::identifier().unwrap();
                    let tag =
                        trust::discovery_tag(&lab.0.join("host"), &name, addr.parse().unwrap())
                            .unwrap();
                    std::fs::write(path, format!("{name} {tag}")).unwrap();
                }
            }
            Event::Activity(Action::Logs, true, _) => {
                use std::fs::OpenOptions;
                let mut log = OpenOptions::new()
                    .append(true)
                    .open(lab.0.join("sample.log"))
                    .unwrap();
                writeln!(log, "共享通道测试").unwrap();
                writeln!(log, r#"{{"deviceLabFps":57.2}}"#).unwrap();
            }
            Event::Waiting(_) if active == sessions => {
                if lab.0.join("builds").exists() {
                    assert_eq!(std::fs::read_dir(lab.0.join("builds")).unwrap().count(), 3);
                }
                assert_eq!(
                    approvals,
                    if ask && std::env::var_os("LAB_TEST_CONTINUITY").is_none() {
                        3
                    } else {
                        0
                    }
                );
                break;
            }
            Event::Verify(_) | Event::End(_) => panic!("unexpected prompt or shutdown"),
            _ => (),
        }
    }
    job.cancel();
    assert!(ended(&job).is_err());
}

#[test]
fn approval_is_per_connection_and_cannot_be_resumed() {
    assert_eq!(Mode::default(), Mode::Ask);
    let lab = Lab::new();
    let (job, addr) = lab.start(Operation::Workspace(Mode::Ask));
    let mut first = lab
        .connect(&addr, hub::PURPOSE, Some((&job, true)))
        .unwrap();
    first.send(b"connect").unwrap();
    assert_eq!(first.recv().unwrap(), b"ask");
    drop(first);
    for (req, answer) in [
        (b"resume".as_slice(), None),
        (b"connect", Some(false)),
        (b"connect", Some(true)),
    ] {
        let mut c = lab.connect(&addr, hub::PURPOSE, None).unwrap();
        c.send(req).unwrap();
        if let Some(yes) = answer {
            assert_eq!(c.recv().unwrap(), b"pending");
            loop {
                match next(&job) {
                    Event::Verify(q) => {
                        assert!(!q.pairing);
                        q.answer(yes);
                        break;
                    }
                    Event::Access(_) => panic!("feature before approval"),
                    _ => (),
                }
            }
            if !yes {
                assert_eq!(c.recv().unwrap(), b"denied");
                continue;
            }
            assert_eq!(c.recv().unwrap(), b"ask");
            send_frame(&mut c, 1, 1, monitor::SCOPE);
            loop {
                match next(&job) {
                    Event::Access(r) => {
                        assert_eq!(r.action, Action::Performance);
                        assert!(r.grant(Operation::Performance));
                        break;
                    }
                    Event::Verify(_) => panic!("separate authorization"),
                    _ => (),
                }
            }
            assert_eq!(frame(&mut c), (1, 2, vec![]));
            send_frame(&mut c, 1, 3, b"monitor.start");
            DeviceInfo::read(frame(&mut c).2.as_slice()).unwrap();
            send_frame(&mut c, 2, 1, b"not-an-operation");
            assert_eq!(frame(&mut c).1, 6);
            assert_eq!(frame(&mut c).1, 4);
            send_frame(&mut c, 1, 3, b"monitor.next");
            assert!(
                crate::metrics::Sample::parse(&frame(&mut c).2)
                    .unwrap()
                    .total_bytes
                    > 0
            );
            job.cancel();
            assert!(c.recv().is_err());
        } else {
            assert_eq!(c.recv().unwrap(), b"manual");
        }
    }
    assert!(ended(&job).is_err());
    assert!(TcpStream::connect(addr).is_err());
}

#[test]
fn existing_pair_can_upgrade_to_full_and_reconnect_without_prompt() {
    let lab = Lab::new();
    let (old, addr) = lab.start(Operation::Performance);
    let mut before = lab
        .connect(&addr, monitor::SCOPE, Some((&old, true)))
        .unwrap();
    before.send(b"monitor.start").unwrap();
    DeviceInfo::read(before.recv().unwrap().as_slice()).unwrap();
    drop(before);
    old.cancel();
    assert!(ended(&old).is_err());
    let (job, addr) = lab.start(Operation::Workspace(Mode::Full));
    for op in [b"connect".as_slice(), b"resume"] {
        let mut client = lab.connect(&addr, hub::PURPOSE, None).unwrap();
        client.send(op).unwrap();
        assert_eq!(client.recv().unwrap(), b"full");
        let worker = thread::spawn(move || check_perf(&mut client));
        loop {
            match next(&job) {
                Event::Access(r) => {
                    assert!(r.grant(Operation::Performance));
                    break;
                }
                Event::Verify(_) => panic!("unexpected consent"),
                _ => (),
            }
        }
        worker.join().unwrap();
    }
    job.cancel();
    assert!(ended(&job).is_err());
}

#[test]
fn same_debug_session_survives_transport_and_host_restart_but_not_end() {
    let lab = Lab::new();
    let (job, addr) = lab.start(Operation::Workspace(Mode::Ask));
    let mut c = lab
        .connect(&addr, hub::PURPOSE, Some((&job, true)))
        .unwrap();
    let id = window::identifier().unwrap();
    let begin = format!("connect:{id}");
    let resume = format!("resume:{id}");
    c.send(begin.as_bytes()).unwrap();
    assert_eq!(c.recv().unwrap(), b"ask");
    drop(c);
    let attempt = |msg: &str, expected: &[u8]| {
        let mut c = lab.connect(&addr, hub::PURPOSE, None).unwrap();
        c.send(msg.as_bytes()).unwrap();
        assert_eq!(c.recv().unwrap(), expected);
        c
    };
    drop(attempt("resume", b"manual"));
    drop(attempt(&format!("resume-ssh:{id}"), b"manual"));
    drop(attempt(
        &format!("resume:{}", window::identifier().unwrap()),
        b"manual",
    ));
    let c = attempt(&resume, b"ask");
    send_pulse_and_wait(c);
    let state = serde_json::to_vec(&job.checkpoint().unwrap()).unwrap();
    job.cancel();
    assert!(ended(&job).is_err());
    let job = Job::restore(
        &addr,
        Mode::Ask,
        lab.0.join("host"),
        serde_json::from_slice(&state).unwrap(),
    )
    .unwrap();
    let mut restored = attempt(&resume, b"ask");
    send_frame(&mut restored, 0, 5, b"end");
    assert!(restored.recv().is_err());
    assert!(job.checkpoint().is_none());
    drop(attempt(&resume, b"manual"));
    job.cancel();
    assert!(ended(&job).is_err());
    let restarted = Job::start(&addr, Operation::Workspace(Mode::Ask), lab.0.join("host")).unwrap();
    drop(attempt(&resume, b"manual"));
    restarted.cancel();
    assert!(ended(&restarted).is_err());
}

fn send_pulse_and_wait(mut s: Session) {
    send_frame(&mut s, 0, 5, &[]);
    assert_eq!(frame(&mut s), (0, 5, vec![]));
}

#[test]
fn only_host_can_remember_a_live_peer_without_interrupting_debugging() {
    let lab = Lab::new();
    let (job, addr) = lab.start(Operation::Workspace(Mode::Ask));
    assert!(job.trust_current().is_err());
    let mut c = lab
        .connect(&addr, hub::PURPOSE, Some((&job, true)))
        .unwrap();
    c.send(b"connect").unwrap();
    assert_eq!(c.recv().unwrap(), b"ask");
    job.trust_current().unwrap();
    drop(c);
    for _ in 0..2 {
        let mut client = lab.connect(&addr, hub::PURPOSE, None).unwrap();
        client.send(b"connect").unwrap();
        assert_eq!(client.recv().unwrap(), b"full");
    }
    job.cancel();
    assert!(ended(&job).is_err());
    assert!(job.trust_current().is_err());
    let (new, addr) = lab.start(Operation::Workspace(Mode::Ask));
    let mut client = lab.connect(&addr, hub::PURPOSE, None).unwrap();
    client.send(b"connect").unwrap();
    assert_eq!(client.recv().unwrap(), b"pending");
    new.cancel();
}

#[test]
fn first_pair_reports_full_only_after_the_local_host_saves_trust() {
    for save in [false, true] {
        let lab = Lab::new();
        let (job, addr) = lab.start(Operation::Workspace(Mode::Ask));
        let mut c = Session::device(
            TcpStream::connect(&addr).unwrap(),
            true,
            hub::PURPOSE,
            &lab.0.join("mac"),
            |code, _| {
                let q = question(&job);
                assert!(q.pairing && q.text.lines().nth(1) == Some(code));
                q.allow_and_remember();
                Ok(())
            },
        )
        .unwrap();
        c.send(b"connect").unwrap();
        let Event::SaveTrust(ack) = next(&job) else {
            panic!("expected local save")
        };
        if save {
            job.trust_current().unwrap();
        }
        ack.send(()).unwrap();
        let expected: &[u8] = if save { b"full" } else { b"ask" };
        assert_eq!(c.recv().unwrap(), expected);
        drop(c);
        let mut again = lab.connect(&addr, hub::PURPOSE, None).unwrap();
        again.send(b"resume").unwrap();
        let resumed: &[u8] = if save { b"full" } else { b"manual" };
        assert_eq!(again.recv().unwrap(), resumed);
        job.cancel();
    }
}

#[test]
fn declining_first_pair_keeps_workspace_available_without_trusting_peer() {
    let lab = Lab::new();
    let (job, addr) = lab.start(Operation::Workspace(Mode::Ask));
    assert!(
        lab.connect(&addr, hub::PURPOSE, Some((&job, false)))
            .is_err()
    );
    while !matches!(next(&job), Event::Waiting(_)) {}
    assert!(!lab.0.join("mac").exists() && !lab.0.join("host").exists());
    let mut client = lab
        .connect(&addr, hub::PURPOSE, Some((&job, true)))
        .unwrap();
    client.send(b"connect").unwrap();
    assert_eq!(client.recv().unwrap(), b"ask");
    job.cancel();
    assert!(ended(&job).is_err());
}

#[test]
fn move_listener_keeps_pair_and_pending_approval_deadline() {
    let lab = Lab::new();
    let (job, old) = lab.start(Operation::Workspace(Mode::Ask));
    let mut first = lab.connect(&old, hub::PURPOSE, Some((&job, true))).unwrap();
    let id = window::identifier().unwrap();
    first.send(format!("connect:{id}").as_bytes()).unwrap();
    assert_eq!(first.recv().unwrap(), b"ask");
    drop(first);
    while !matches!(next(&job), Event::Waiting(_)) {}
    let host = lab.0.join("host");
    let before = std::fs::read(&host).unwrap();
    let replacement = TcpListener::bind("127.0.0.1:0").unwrap();
    let new = replacement.local_addr().unwrap().to_string();
    assert!(job.rebind(&new).is_err());
    assert!(job.rebind("0.0.0.0:47321").is_err());
    drop(replacement);
    job.rebind(&new).unwrap();
    assert!(matches!(next(&job),Event::Waiting(addr) if addr==new));
    assert!(TcpStream::connect(&old).is_err());
    let mut client = lab.connect(&new, hub::PURPOSE, None).unwrap();
    client.send(format!("resume:{id}").as_bytes()).unwrap();
    assert_eq!(client.recv().unwrap(), b"ask");
    assert_eq!(before, std::fs::read(&host).unwrap());
    assert_ne!(
        trust::discovery_tag(&host, "a", old.parse().unwrap()).unwrap(),
        trust::discovery_tag(&host, "a", new.parse().unwrap()).unwrap()
    );
    assert_ne!(
        trust::discovery_tag(&host, "a", new.parse().unwrap()).unwrap(),
        trust::discovery_tag(&host, "b", new.parse().unwrap()).unwrap()
    );
    job.cancel();
    assert!(ended(&job).is_err());
    assert!(job.rebind(&old).is_err());
}

#[test]
fn moving_adapter_must_be_unambiguous() {
    use trust::adapter_address;
    let old = "192.168.10.20:47321".parse().unwrap();
    let host = "192.168.20.30".parse().unwrap();
    let mut avail = vec![
        (host, "wifi".to_string()),
        ("10.0.0.1".parse().unwrap(), "vpn".into()),
    ];
    assert_eq!(adapter_address("wifi", old, &avail), Some(host));
    assert_eq!(adapter_address("old", old, &avail), None);
    assert_eq!(adapter_address("", old, &avail), None);
    avail.push(("192.168.20.31".parse().unwrap(), "wifi".into()));
    assert_eq!(adapter_address("wifi", old, &avail), None);
    avail.push((*old.ip(), "wifi".into()));
    assert_eq!(adapter_address("wifi", old, &avail), Some(*old.ip()));
    assert_eq!(
        adapter_address("wifi", "127.0.0.1:47321".parse().unwrap(), &avail),
        None
    );
}
