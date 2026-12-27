"""Two independent paired loopback hosts, one console, one MCP request."""
import contextlib
import hashlib
import os
from pathlib import Path
import re
import select
import subprocess
import tempfile
import zipfile
from mcp_lab_smoke import until
from session_smoke import BIN, mcp, terminal, wait_for
from window_smoke import fixture_path


def test(fixture, root):
    with zipfile.ZipFile(root/"sample.zip","w") as archive:
        archive.writestr("test/scene.exe",b"panel fixture")
    sha = hashlib.sha256((root/"sample.zip").read_bytes()).hexdigest()
    os.environ.update(HOME=str(root), TMPDIR=str(root), LAB_PARALLEL="1", LAB_TEST_BUILDS="1")
    with contextlib.ExitStack() as stack:
        hosts=[stack.enter_context(terminal(fixture,"--ignored","--nocapture","console_reconnect_fixture",capture_result=True)) for _ in range(2)]
        ports=[re.search(rb"ready 127\.0\.0\.1:(\d+)",wait_for(fd,"ready 127.0.0.1:")).group(1).decode() for _,fd in hosts]
        ui=stack.enter_context(subprocess.Popen([BIN/"console-test","parallel",root,*ports],
            stdin=subprocess.PIPE,stdout=subprocess.PIPE,bufsize=0))
        stack.callback(lambda: ui.terminate() if ui.poll() is None else None)
        for _,fd in hosts:
            assert select.select([ui.stdout],[],[],12)[0]
            code=ui.stdout.readline().strip()
            assert code and code in wait_for(fd,"校验码")
            os.write(fd,code+b"\n")
            ui.stdin.write(code+b"\n")
        assert select.select([ui.stdout],[],[],12)[0] and ui.stdout.readline().strip()==b"ready"
        with mcp("mcp-lab") as client:
            ids=[d["deviceId"] for d in client.tool("device_list")["devices"] if d["connected"]]
            assert len(set(ids))==2
            client.tool("device_run_parallel",True,device_ids=ids[:1]*2,app="local.zip",sha256=sha)
            def runs():
                return [item["result"]["run"] for item in client.tool("device_parallel_status",device_ids=ids)["devices"]]
            assert all(v["state"]=="idle" for v in runs())
            client.tool("device_run_parallel",device_ids=ids,app="local.zip",sha256="0"*64)
            failed=until(runs,lambda r:all(v["state"]=="failed" for v in r))
            assert all("摘要不一致" in v["failure"] and not v["pid"] for v in failed)
            jobs=client.tool("device_run_parallel",device_ids=ids,app="local.zip",sha256=sha)["devices"]
            result=until(runs,lambda r:all(v["state"]=="running" and "test scene ready" in v["output"] for v in r))
            assert len({v["pid"] for v in result})==2
            assert all(v["sha256"]==sha and v["runId"]==j["result"]["runId"] for v,j in zip(result,jobs))
            client.tool("device_stop_run",device_id=ids[0],run_id=result[0]["runId"])
            remaining=until(runs,lambda r:r[0]["state"]=="stopped")
            assert remaining[1]["state"]=="running"
            for device in ids:
                client.tool("device_disconnect",device_id=device)
            until(lambda:client.tool("device_list")["devices"],lambda rows:all(d["state"]=="disconnected" for d in rows))
        (root/"done").touch()
        assert ui.wait(timeout=5)==0
        for host,fd in hosts:
            assert host.wait(timeout=8)==0 and b"test result: ok" in host.stdout.read()
        print("PASS two paired loopback hosts, invalid digest refused by both, distinct PIDs, independent stop and cleanup")


if __name__=="__main__":
    fixture=fixture_path()
    with tempfile.TemporaryDirectory(dir="/tmp",prefix="dl-parallel-") as home:
        test(fixture,Path(home))
