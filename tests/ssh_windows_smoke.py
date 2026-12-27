"""Explicit test only. Supply an existing isolated D-drive scratch directory."""
from pathlib import Path
import hashlib, json, os, re, select, subprocess, sys, tempfile, time

worker, ip, alias, folder = sys.argv[1:]
assert re.fullmatch(r'DeviceLab-Check-[a-f0-9]{8}', folder)
remote = 'D:/'+folder
args = [worker,'ssh-worker',ip,alias]

def invoke(kind, expected=0, **options):
    req = json.dumps(dict(kind=kind, **options)).encode()+b'\n'
    p = subprocess.run(args,input=req,capture_output=True,timeout=20)
    assert p.returncode == expected,(p.returncode,p.stderr[:700],p.stdout[:300])
    return p.stdout, p.stderr

out,err = invoke('exec',shell='powershell',cwd=remote,command="[Console]::WriteLine('测试' + (Get-Location).Path); [Console]::Error.WriteLine('test-stderr'); exit 17",expected=17)
assert ('测试D:\\'+folder).encode() in out and b'test-stderr' in err,(out,err)
print('PASS PowerShell cwd, Unicode stdout, stderr and exit 17',flush=True)
out,_=invoke('exec',shell='cmd',cwd=remote,command='cd')
assert folder.encode() in out,out
print('PASS cmd working directory',flush=True)
with tempfile.TemporaryDirectory() as tmp:
    src=Path(tmp)/'data a.bin'
    dst=Path(tmp)/'data b.bin'
    src.write_bytes(os.urandom(32768))
    path=remote+'/data test.bin'
    invoke('transfer',direction='upload',local=str(src),remote=path)
    invoke('transfer',direction='download',local=str(dst),remote=path)
    assert src.read_bytes()==dst.read_bytes()
    dst.write_bytes(src.read_bytes()[:77])
    invoke('transfer',direction='download',local=str(dst),remote=path,resume=True)
    assert src.read_bytes()==dst.read_bytes()
    print('PASS SFTP round trip + download resume SHA-256',hashlib.sha256(dst.read_bytes()).hexdigest(),flush=True)
    tree=Path(tmp)/"tree"
    (tree/"child").mkdir(parents=True)
    (tree/"child"/"sample.txt").write_text("测试目录")
    invoke('transfer',direction='upload',local=str(tree),remote=remote+"/sftp-tree",recursive=True)
    invoke('transfer',direction='download',local=str(Path(tmp)/"copy"),remote=remote+"/sftp-tree",recursive=True)
    assert (Path(tmp)/"copy"/"child"/"sample.txt").read_text()=="测试目录"
    print("PASS SFTP recursive upload and download",flush=True)
p=subprocess.Popen(args,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
try:
    p.stdin.write(b'{"kind":"terminal"}\n')
    p.stdin.flush()
    data=b''
    def receive(marker):
        global data
        deadline=time.monotonic()+10
        while time.monotonic()<deadline:
            if not select.select([p.stdout],[],[],.1)[0]: continue
            chunk=os.read(p.stdout.fileno(),4096)
            if not chunk: break
            data+=chunk
            if b'\x1b[6n' in chunk:
                p.stdin.write(b'\x1b[1;1R')
                p.stdin.flush()
            if marker in data: return
        raise AssertionError((marker, len(data),p.poll()))
    receive(b'>')
    for line in [f'cd /d "{remote}"','echo DL_TERM_%CD%']:
        p.stdin.write(line.encode()+b'\r')
        p.stdin.flush()
    receive(b'DL_TERM_D:\\'+folder.encode())
    p.stdin.write(b'exit\r')
    p.stdin.flush()
    assert p.wait(timeout=10)==0
    print('PASS remote interactive PTY, two commands in same directory, normal exit')
finally:
    if p.poll() is None:
        p.terminate()
        p.wait(timeout=5)
