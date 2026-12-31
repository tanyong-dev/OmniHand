//! The GUI owns screen capture, consent and input. This worker only transports
//! bounded data through anonymous pipes, never command line secrets.
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use device_lab::pairing::signal::assist::{Desktop, MAX_JPEG, Policy, Share};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{self, BufRead, Read, Write},
    thread,
    time::Duration,
};

#[derive(Deserialize)]
struct Start {
    policy: Policy,
    password: String,
    refresh: bool,
    number: u32,
}

fn read(max: usize) -> Result<String> {
    let mut line = String::new();
    io::stdin()
        .lock()
        .take(max as u64 + 1)
        .read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "本地会话已关闭");
    line.pop();
    Ok(line)
}
fn emit(value: serde_json::Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()?;
    Ok(())
}
pub fn run() -> Result<()> {
    let args: Start =
        serde_json::from_str(&read(1024)?).map_err(|_| anyhow::anyhow!("连接设置无效"))?;
    if args.number != 0 {
        let mut session = Desktop::connect(args.number, &args.password, || {
            let _ = emit(json!({"waiting":true}));
        })?;
        let mut events = Vec::new();
        let mut remembered = true;
        loop {
            let frame = session.request(&events)?;
            if remembered {
                remembered = session.remember().is_ok();
            }
            emit(json!({"image":STANDARD.encode(frame),"remembered":remembered}))?;
            events = serde_json::from_str(&read(4096)?)?;
        }
    }
    let mut share = Share::start(args.policy, &args.password, args.refresh)?;
    let mut last = None;
    loop {
        let (id, code, online) = share.details();
        let state = (id, code.to_owned(), online);
        if last.as_ref() != Some(&state) {
            emit(json!({"number":id,"code":code,"online":online}))?;
            last = Some(state);
        }
        if let Some(request) = share.poll()? {
            emit(json!({"approve":true}))?;
            ensure!(read(16)? == "allow", "已拒绝");
            let mut session = request.approve()?;
            loop {
                let events = session.input()?;
                emit(json!({"events":events}))?;
                let jpeg = STANDARD.decode(read(MAX_JPEG * 2)?)?;
                session.frame(&jpeg)?;
            }
        }
        thread::sleep(Duration::from_millis(120));
    }
}
