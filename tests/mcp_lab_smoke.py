"""Run the unified stdio tools against the GUI and real loopback transport."""
import base64
import json
import os
from pathlib import Path
import re
import select
import subprocess
import tempfile
import time
import threading
import contextlib
import zipfile

from session_smoke import BIN, mcp, terminal, wait_for
from window_smoke import fixture_path


def until(read, check, timeout=9):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        state = read()
        if check(state):
            return state
        time.sleep(.1)
    raise AssertionError(state)


@contextlib.contextmanager
def consume_progress(fd):
    # The simulated host logs to a PTY. Drain it only after approval so it
    # cannot stall the packet reader on a larger transfer.
    done = threading.Event()
    def consume():
        while not done.is_set():
            if select.select([fd], [], [], .05)[0] and not os.read(fd,4096):
                return
    reader = threading.Thread(target=consume)
    reader.start()
    try:
        yield
    finally:
        done.set()
        reader.join()


def scenario(client, root, fd, ask):
    paired, new = client.tool("device_list")["devices"]
    assert paired["paired"] and not new["paired"]
    client.tool("device_connect", True, device_id=new["deviceId"])
    client.tool("device_connect", True, device_id="unregistered")
    target = {"device_id":paired["deviceId"]}

    client.tool("device_capabilities",True,**target)
    def status():
        return client.tool("device_status", **target)

    def picture():
        result = client.request("tools/call", dict(name="device_capture", arguments=target))
        assert not result.get("isError"), result
        text, image = result["content"]
        data = base64.b64decode(image["data"], validate=True)
        assert data.startswith(b"\x89PNG\r\n\x1a\n")
        return json.loads(text["text"])["frame"], data

    client.tool("device_ssh_terminal",True,**target)
    def run_status():
        return client.tool("device_run_status", **target)

    def approval(n, answer):
        wait_for(fd, f"approval {n}")
        client.tool("device_ssh_terminal", True, **target)
        pending = until(status, lambda s: s["state"] == "awaitingApproval")
        assert "metrics" not in pending and "lines" not in pending["logs"]
        client.tool("device_capture", True, **target)
        client.tool("device_focus_app", True, name="示例", **target)
        client.tool("device_open_app", True, name="vscode", **target)
        client.tool("device_close_app", True, app_id="0"*24, **target)
        client.tool("device_send_zip", True, path=str(root/"sample.zip"), **target)
        client.tool("device_run", True, app="local.zip", **target)
        os.write(fd, answer + b"\n")

    client.tool("device_capture", True, **target)
    if ask:
        client.tool("device_connect", **target)
        approval(1, b"deny")
        denied = until(status, lambda s:s["state"]=="disconnected")
        assert "拒绝" in denied["message"], denied
    for i in range(2):
        client.tool("device_connect", **target)
        if ask:
            approval(i+2, b"allow")
        if os.getenv("LAB_EMPTY_TARGET"):
            until(status,lambda s:s["state"]=="connected" and "等待 Mac" in s["window"]["error"])
            selected=client.tool("device_focus_app",name="示例 · 总览",**target)
            assert selected["state"]=="active",selected
            print("PASS start without Windows selection",ask,i,flush=True)
        ok = until(status, lambda s:s["window"].get("interactive")
                   and "current" in s.get("metrics",{}) and "共享通道测试" in s["logs"].get("lines",[]))
        assert ok.get("appReportedFps")==57.2,ok
        caps=client.tool("device_capabilities",**target)
        assert caps["sshConfigured"]==ask and "window.input" in caps["core"]
        assert caps["extensions"][0]["state"]=="missing"
        assert client.tool("extension_list",**target)["extensions"]==caps["extensions"]
        client.tool("extension_install",True,extension_id="device-lab.browser",**target)
        client.tool("extension_call",True,extension_id="device-lab.browser",tool="browser_probe",**target)
        assert ok["mode"] == ("审批授权" if ask else "完全授权")
        assert ok["ssh"]["configured"] == ask and not ok["ssh"]["jobs"]
        if ask:
            # Only an invalid profile. The worker must reject it before connecting.
            task=client.tool("device_ssh_exec",command="echo test",shell="cmd",**target)
            failed=until(lambda:client.tool("device_ssh_read",job_id=task["jobId"],**target),
                         lambda r:r["state"]=="failed")
            assert "不一致" in failed["stderr"] and failed["exitCode"]!=0,failed
            assert status()["ssh"]["jobs"][0]["jobId"] == task["jobId"]
            client.tool("device_ssh_write", True, job_id=task["jobId"],text="hi",**target)
        else:
            client.tool("device_ssh_terminal",True,**target)
        sid = ok["metrics"]["sessionId"]
        if i == 0:
            client.tool("device_connect", **target)
            assert status()["metrics"]["sessionId"] == sid
            frame, old = picture()
            assert client.tool("device_click", frame=frame, x=5, y=6, **target)["sent"]
            assert picture()[1] != old
            client.tool("device_click", True, frame=frame, x=5, y=6, **target)
            client.tool("device_send_zip", True, path="relative.zip", **target)
        else:
            assert sid != previous and picture()[1] == old
        with consume_progress(fd):
            last, _ = picture()
            menu=client.tool("device_windows",**target)
            assert menu["count"]==2 and len(menu["windows"])==2,menu
            client.tool("device_view_desktop",**target)
            desk=until(status,lambda s:s["window"].get("desktop") and s["window"]["state"]=="active")
            assert not desk["window"]["interactive"]
            token,_=picture()
            client.tool("device_click",True,frame=token,x=10,y=8,**target)
            entry=menu["windows"][0]
            selected=client.tool("device_focus_app",name=entry["exe"],pid=entry["pid"],candidate=entry["candidate"],**target)
            assert selected["state"]=="active",selected
            assert client.tool("device_window_lock",locked=True,**target)["locked"]
            client.tool("device_view_desktop",True,**target)
            client.tool("device_open_app",True,name="VSCode",**target)
            client.tool("device_focus_app",True,name="示例",**target)
            client.tool("device_run",True,app="local.zip",**target)
            assert run_status()["state"]=="idle"
            assert len(client.tool("device_processes",**target)["processes"])==2
            rec=until(status,lambda s:s["replay"]["frames"]>=3)
            assert rec["window"]["locked"]
            photo=client.request("tools/call",dict(name="device_replay",arguments=dict(**target,back_ms=0)))
            assert not photo.get("isError"),photo
            meta=json.loads(photo["content"][0]["text"])
            assert "frame" not in meta and meta["readOnly"]
            assert base64.b64decode(photo["content"][1]["data"]).startswith(b"\xff\xd8")
            old_frame,_=picture()
            if i==0:
                (root/"interrupt").touch()
                resumed=until(status,lambda s:s.get("metrics",{}).get("sessionId") not in [None,sid] and s["window"].get("appId")==selected["appId"] and s["window"]["state"]=="active" and s["replay"]["recording"],timeout=14)
                sid=resumed["metrics"]["sessionId"]
                assert resumed["window"]["locked"]
                client.tool("device_click",True,frame=old_frame,x=5,y=6,**target)
                assert any("断线" in line for line in resumed["logs"]["lines"])
            assert not client.tool("device_window_lock",locked=False,**target)["locked"]
            print("PASS window lock, process grouping, historical JPEG and reconnect",flush=True)
            print("PASS menu, read-only desktop, switch to selected app",flush=True)
            client.tool("device_focus_app",True,name="  ",**target)
            assert client.tool("device_focus_app",name="missing.exe",**target)["state"]=="notFound"
            rows=client.tool("device_focus_app",name="示例",**target)
            assert rows["state"]=="ambiguous" and rows["count"]==2
            item=next(x for x in rows["matches"] if "进度" in x["title"])
            client.tool("device_focus_app",True,name="示例",pid=5,candidate=item["candidate"],**target)
            chosen=client.tool("device_focus_app",name="示例",candidate=item["candidate"],**target)
            assert chosen["state"]=="active" and chosen["application"]["pid"]==6,chosen
            assert status()["window"]["appId"]==chosen["appId"]
            client.tool("device_click",True,frame=last,x=5,y=6,**target)
            client.tool("device_focus_app",True,name="示例",candidate=item["candidate"],**target)
            first,png=picture()
            assert client.tool("device_click",frame=first,x=5,y=6,**target)["sent"]
            assert picture()[1]!=png
            matched=client.tool("device_focus_app",name="DEMOAPP.exe",pid=5,**target)
            assert matched["state"]=="active" and "总览" in matched["application"]["title"],matched
            assert picture()[1]==png
            assert status()["metrics"]["sessionId"]==sid
            client.tool("device_open_app",True,name="../fake.exe",**target)
            assert client.tool("device_open_app",name="unlisted",**target)["state"]=="notFound"
            groups=client.tool("device_open_app",name="示例",**target)
            assert groups["state"]=="ambiguous" and groups["focusName"]=="DemoApp.exe"
            client.tool("device_close_app",True,app_id=chosen["appId"],**target)
            assert client.tool("device_close_app",app_id=matched["appId"],**target)["state"]=="exited"
            client.tool("device_close_app",True,app_id=matched["appId"],**target)
            opened=client.tool("device_open_app",name="VSCode",**target)
            assert opened["state"]=="active" and opened["application"]["exe"]=="Code.exe" and opened["launched"],opened
            assert picture()[1]==png
            assert status()["metrics"]["sessionId"]==sid
            print("PASS close, stale close rejected, launch and auto-attach",ask,i,flush=True)
            print("PASS automatic app lookup, disambiguation, stale input, capture and switch",ask,i,flush=True)
        if i==0:
            client.tool("device_send_zip", path=str(root/"sample.zip"), **target)
            sent = until(status, lambda s: s["transfer"]["verified"] and s["transfer"]["state"]=="idle")
            assert sent["transfer"]["progress"] == 100 and len(sent["transfer"]["sha256"]) == 64
        apps = client.tool("device_apps", **target)["apps"]
        assert [a["app"] for a in apps] == ["local.zip","update.sha256","wrong.sha256"]
        assert run_status()["state"] == "idle"
        client.tool("device_run", True, app="../local.zip", **target)
        if i == 0:
            client.tool("device_run", app="wrong.sha256", **target)
            wrong=until(run_status,lambda r:r["state"]=="failed")
            assert "摘要不一致" in wrong["failure"],wrong
            until(status,lambda s:s["window"]["state"]=="idle")
        if i==0:
            batch=dict(device_ids=[paired["deviceId"],new["deviceId"]],app="update.sha256",sha256=apps[1]["sha256"])
            submitted=client.tool("device_run_parallel",**batch)["devices"]
            assert "error" in submitted[1],submitted
            task=submitted[0]["result"]
        else:
            task=client.tool("device_run",app="local.zip",**target)
        run_id=task["runId"]
        result=until(run_status,lambda r:r["state"]=="running" and "test scene ready" in r["output"])
        assert result["sha256"]==apps[1]["sha256"] and result["pid"]
        until(status,lambda s:s["window"].get("runId")==run_id and s["window"]["state"]=="active")
        client.tool("device_run", True, app="local.zip", **target)
        client.tool("device_stop_run", True, run_id="old", **target)
        client.tool("device_follow_run", True, run_id="old", **target)
        if i == 0:
            assert "test scene ready" in client.tool("device_logs",**target)["managed"]["output"]
            stale, _ = picture()
            (root/"interrupt").touch()
            reconnected=until(status,lambda s:s.get("metrics",{}).get("sessionId") not in [None,sid] and s["window"].get("runId")==run_id and s["window"]["state"]=="active",timeout=14)
            sid=reconnected["metrics"]["sessionId"]
            reports=client.tool("device_parallel_status",device_ids=batch["device_ids"])["devices"]
            assert reports[0]["result"]["run"]["pid"]==result["pid"],reports
            assert reports[0]["result"]["run"]["runId"]==run_id
            client.tool("device_click",True,frame=stale,x=5,y=6,**target)
            print("PASS parallel dispatch with partial failure, process output and PID preserved",flush=True)
            client.tool("device_follow_run",run_id=run_id,**target)
            until(status,lambda s:s["window"].get("runId")==run_id and s["window"]["state"]=="active")
            assert run_status()["pid"] == result["pid"]
            client.tool("device_click",True,frame=stale,x=5,y=6,**target)
        frame, before = picture()
        assert client.tool("device_click",frame=frame,x=5,y=6,**target)["sent"]
        assert picture()[1] != before
        # Drain the fixture PTY during repeated input and captures as well as uploads.
        with consume_progress(fd):
            client.tool("device_capture",True,wait_ready_ms=10001,**target)
            reply=client.request("tools/call",dict(name="device_capture",arguments=dict(**target,native=True,wait_ready_ms=20)))
            meta=json.loads(reply["content"][0]["text"])
            assert meta["native"] and meta["visualState"]=="sparse",meta
            print("PASS native screenshot and visual state",flush=True)
            frame, previous_png = picture()
            for region in (None,[2,4,60,33]):
                reply=client.request("tools/call",dict(name="device_preview",arguments=dict(**target,edge=640,region=region)))
                meta,image=reply["content"]
                jpeg=base64.b64decode(image["data"],validate=True)
                assert image["mimeType"]=="image/jpeg" and jpeg[:2]==b"\xff\xd8" and jpeg[-2:]==b"\xff\xd9"
                m=json.loads(meta["text"])
                assert [m["width"],m["height"]]==([128,72] if region is None else [60,33])
            client.tool("device_preview",True,region=[99,60,30,88],**target)
            print("PASS read-only JPEG preview and native crop without consuming input frame",flush=True)
            for action in [dict(kind="click",x=4,y=7),dict(kind="double_click",x=12,y=6),
                           dict(kind="right_click",x=5,y=7),dict(kind="scroll",x=20,y=20,ticks=-3),
                           dict(kind="drag",x=8,y=6,to_x=100,to_y=50),dict(kind="slider",x=8,y=6,to_x=95),
                           dict(kind="text",text="模型 🚀"),dict(kind="key",key="f8")]:
                args=dict(**target,frame=frame,action=action,wait_ms=30)
                reply=client.request("tools/call",dict(name="device_input",arguments=args))
                assert not reply.get("isError"),reply
                meta,image=reply["content"]
                m=json.loads(meta["text"])
                png=base64.b64decode(image["data"],validate=True)
                assert m["sent"] and m["frame"]!=frame and png!=previous_png
                frame,previous_png=m["frame"],png
            client.tool("device_input",True,**args)
            for action in [dict(kind="drag",x=1,y=1,to_x=128,to_y=1),dict(kind="text",text="a\nb"),
                           dict(kind="scroll",x=1,y=1,ticks=0)]:
                client.tool("device_input",True,**target,frame=picture()[0],action=action)
            print("PASS pointer, drag, focused text, keys, returned PNG and invalid inputs",flush=True)
        if i == 0:
            concurrent = os.getenv("LAB_TEST_CONCURRENT_UPLOAD") == "1"
            with consume_progress(fd):
                if concurrent:
                    with zipfile.ZipFile(root/"next.zip", "w") as archive:
                        with archive.open("test/data", "w") as output:
                            block = bytes(1024 * 1024)
                            for _ in range(128):
                                output.write(block)
                    client.tool("device_send_zip", path=str(root/"next.zip"), **target)
                    until(status, lambda s: s["transfer"]["state"]=="active" and 0 < s["transfer"]["progress"] < 100)
                    assert run_status()["pid"] == result["pid"]
                assert client.tool("device_stop_run",run_id=run_id,**target)["stopRequested"]
                if concurrent:
                    progress = status()["transfer"]["progress"]
                    assert 0 < progress < 100, progress
                    print("PASS query and stop during simultaneous upload at",progress,"%",flush=True)
                    until(status,lambda s:s["transfer"]["verified"] and s["transfer"]["state"]=="idle",timeout=25)
            assert not until(run_status,lambda r:r["state"]=="stopped")["cleanupWarning"]
            client.tool("device_follow_run",True,run_id=run_id,**target)
            frozen=until(status,lambda s:s["window"]["state"]=="idle" and not s["replay"]["recording"])
            assert frozen["replay"]["frames"]>0, frozen
        # Drain the fixture PTY before the next handshake. macOS can block
        # diagnostic writes if the collector only reads approval prompts.
        while select.select([fd],[],[],0)[0]:
            if not os.read(fd,4096):
                break
        previous = sid
        client.tool("device_disconnect", **target)
        stopped = until(status,lambda s:s["state"]=="disconnected")
        assert not stopped["ssh"]["jobs"] and stopped["replay"]["frames"]==0
        assert stopped["paired"] and "metrics" not in stopped and "lines" not in stopped["logs"]
        client.tool("device_capture", True, **target)


def run(fixture, root, ask):
    if ask:
        os.environ["LAB_FIXTURE_ASK"] = "1"
    else:
        os.environ.pop("LAB_FIXTURE_ASK", None)
    with mcp("mcp-lab") as client, terminal(fixture, "--ignored", "--nocapture", "console_reconnect_fixture", capture_result=True) as (host, fd):
        client.tool("device_list", True)
        addr = re.search(rb"ready 127\.0\.0\.1:(\d+)",wait_for(fd,"ready 127.0.0.1:"))
        with subprocess.Popen([BIN/"console-test","mcp",root,addr.group(1).decode()],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as ui:
            try:
                assert select.select([ui.stdout],[],[],10)[0]
                token=ui.stdout.readline().strip()
                assert re.fullmatch(rb"[A-F0-9]{4}(?:-[A-F0-9]{4}){7}",token)
                assert token in wait_for(fd,"校验码")
                os.write(fd,token+b"\n")
                ui.stdin.write(token+b"\n")
                assert select.select([ui.stdout],[],[],16)[0] and ui.stdout.readline().strip()==b"ready"
                scenario(client,root,fd,ask)
                (root/"done").touch()
                assert ui.wait(timeout=5)==0
                # Keep Rust's final summary on a pipe. The PTY may drop its
                # last buffered line when the last slave closes on macOS.
                assert host.wait(timeout=8)==0
                result = host.stdout.read()
                assert b"test result: ok. 1 passed; 0 failed" in result, result
                until(lambda:list((root/".device-lab").glob("*")),lambda files:not files)
                client.tool("device_list", True)
            finally:
                if ui.poll() is None:
                    ui.terminate()
                if host.poll() is None:
                    os.write(fd, b"deny\n")
        print("PASS build catalog, digest mismatch, run, output, window binding, click, stop and disconnect cleanup. MCP", "ask with initial rejection" if ask else "full", "connect, status, capture, click, ZIP, disconnect and reconnect",flush=True)


if __name__ == "__main__":
    fixture = fixture_path()
    for ask in [False,True]:
        with tempfile.TemporaryDirectory(dir="/tmp",prefix="dl-mcp-") as home:
            os.environ["LAB_TEST_BUILDS"]="1"
            os.environ["HOME"] = os.environ["TMPDIR"] = home
            root=Path(home)
            with zipfile.ZipFile(root/"sample.zip", "w") as archive:
                archive.writestr("test/scene.exe",b"panel fixture")
                archive.writestr("demo", b"fixture"*65536)
            run(fixture, root, ask)
