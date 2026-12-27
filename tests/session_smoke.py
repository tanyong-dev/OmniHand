"""Run the release binaries on loopback with two PTYs and a real stdio MCP client."""
import contextlib
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import socket
import subprocess
import sys
import tempfile
import time

BIN = Path(sys.argv[1] if len(sys.argv) > 1 else "target/release").resolve()
AGENT = BIN / "device-agent"
LAB = BIN / "device-lab"


def wait_for(fd, text):
    buf = b""
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        if not select.select([fd], [], [], 0.1)[0]:
            continue
        block = os.read(fd, 4096)
        if not block:
            break
        buf += block
        if text.encode() in buf:
            return buf
    raise AssertionError((text, buf.decode(errors="replace")))


@contextlib.contextmanager
def terminal(*args, capture_result=False):
    master, slave = pty.openpty()
    proc = subprocess.Popen(args, stdin=slave, stdout=subprocess.PIPE if capture_result else slave, stderr=slave)
    os.close(slave)
    try:
        yield proc, master
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)
        os.close(master)


class Client:
    def __init__(self, p):
        self.p = p
        self.seq = 0

    def request(self, method, params, notify=False):
        packet = dict(jsonrpc="2.0", method=method, params=params)
        if not notify:
            self.seq += 1
            packet["id"] = self.seq
        self.p.stdin.write((json.dumps(packet) + "\n").encode())
        self.p.stdin.flush()
        if notify:
            return
        for _ in range(10):
            assert select.select([self.p.stdout], [], [], 5)[0], "MCP response timed out"
            response = json.loads(self.p.stdout.readline())
            if response.get("id") == self.seq:
                assert "result" in response, response
                return response["result"]
        raise AssertionError("missing response")

    def tool(self, tool_name, expect_error=False, **arguments):
        result = self.request("tools/call", dict(name=tool_name, arguments=arguments))
        assert bool(result.get("isError")) == expect_error, result
        if not expect_error:
            return result["structuredContent"]


@contextlib.contextmanager
def mcp(mode="mcp"):
    with subprocess.Popen([LAB, mode], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          bufsize=0) as proc:
        try:
            client = Client(proc)
            init = client.request("initialize", dict(protocolVersion="2025-11-25",
                                  capabilities={}, clientInfo={"name": "smoke", "version": "1"}))
            assert "tools" in init["capabilities"], init
            client.request("notifications/initialized", {}, notify=True)
            tools = client.request("tools/list", {})["tools"]
            flags = {t["name"]:t["annotations"]["readOnlyHint"] for t in tools}
            if mode == "mcp-lab":
                assert flags == {"device_processes":True,"device_logs":True,"device_window_lock":False,
                                 "device_run_parallel":False,"device_parallel_status":True,"device_replay":True,"device_capabilities":True,"extension_list":True,"extension_install":False,"extension_enable":False,"extension_disable":False,"extension_remove":False,"extension_call":False,
                                 "device_ssh_exec":False,"device_ssh_terminal":False,"device_ssh_write":False,
                                 "device_ssh_read":True,"device_ssh_stop":False,"device_sftp":False,"device_preview":True,"device_windows":True,"device_view_desktop":False,"device_focus_app":False,"device_open_app":False,"device_close_app":False,"device_apps":True,"device_run":False,"device_run_status":True,"device_stop_run":False,"device_follow_run":False,
                                 "device_list":True, "device_connect":False, "device_status":True,
                                 "device_capture":True, "device_click":False, "device_input":False, "device_send_zip":False,
                                 "device_disconnect":False}, flags
            elif mode == "mcp":
                assert flags == {"device_sessions":True, "device_metrics":True}
            else:
                assert flags == {"window_sessions":True, "window_capture":True, "window_click":False}
            yield client
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.terminate()
                raise


def endpoint():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return "127.0.0.1:" + str(s.getsockname()[1])


def code(fd):
    return re.search(rb"[A-F0-9]{4}(?:-[A-F0-9]{4}){7}", wait_for(fd, "yes")).group(0)


def run():
    with mcp() as client:
        empty = {"sessions": []}
        assert client.tool("device_sessions") == empty
        client.tool("device_metrics", True, session_id="../bad")
        print("PASS MCP initialize, discover, empty list, invalid id")
        addr = endpoint()
        with terminal(AGENT, "share", addr) as (a, af):
            wait_for(af, "device-lab connect")
            with terminal(LAB, "session", addr) as (c, cf):
                assert c.wait(timeout=5) != 0 and a.wait(timeout=5) != 0
        print("PASS one-time sharing rejects live scope")
        ids = set()
        for stop_at_agent in (True, False):
            addr = endpoint()
            with terminal(AGENT, "session", addr) as (a, af):
                wait_for(af, "device-lab session")
                with terminal(LAB, "session", addr) as (c, cf):
                    assert code(af) == code(cf)
                    os.write(cf, b"yes\n")
                    assert client.tool("device_sessions") == empty
                    os.write(af, b"yes\n")
                    wait_for(cf, "#1 ")
                    sessions = client.tool("device_sessions")["sessions"]
                    assert len(sessions) == 1 and sessions[0]["endpoint"] == addr
                    sid = sessions[0]["sessionId"]
                    assert sid not in ids
                    ids.add(sid)
                    first = client.tool("device_metrics", session_id=sid)
                    assert first["current"]["totalBytes"] > 0, first
                    wait_for(cf, "#3 ")
                    last = client.tool("device_metrics", session_id=sid)
                    assert last["sequence"] > first["sequence"]
                    assert last["last30s"]["samples"] >= 3
                    assert json.loads(subprocess.check_output([LAB,"metrics",sid]))["sessionId"]==sid
                    print("PASS multiple reads", last["sequence"], last["current"])
                    if stop_at_agent:
                        a.send_signal(signal.SIGSTOP)
                        try:
                            time.sleep(3.4)
                            assert client.tool("device_sessions") == empty
                            client.tool("device_metrics", True, session_id=sid)
                        finally:
                            a.send_signal(signal.SIGCONT)
                        wait_for(cf, "#4 ")
                        assert client.tool("device_metrics", session_id=sid)["sequence"] > 3
                        print("PASS stale data suppressed during pause and new samples resumed")
                        os.write(af, b"\n")
                    else:
                        c.send_signal(signal.SIGINT)
                    closed = [a.wait(timeout=5), c.wait(timeout=5)]
                    assert closed[0 if stop_at_agent else 1] == 0, closed
            assert client.tool("device_sessions") == empty
            client.tool("device_metrics", True, session_id=sid)
            assert not list((Path.home()/".device-lab").glob("*.sock"))
            print("PASS disconnect, stale ID refused, socket removed",
                  "agent" if stop_at_agent else "controller")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="dl-check-") as home:
        os.environ["HOME"] = home
        run()
