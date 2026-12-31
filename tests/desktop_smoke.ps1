# Only use a fresh, isolated directory containing the test binaries.
param([switch]$IdleOnly, [switch]$MeasureIdle)
$ErrorActionPreference = 'Stop'
function Measure-IdleSample([string]$stage) {
    $ui.Refresh()
    if($ui.HasExited -or !$ui.Responding){throw 'Test window unavailable'}
    Report ("MEM " + $stage + " ws=" + $ui.WorkingSet64 + " privateBytes=" + $ui.PrivateMemorySize64 +
        " cpuMs=" + [int]$ui.TotalProcessorTime.TotalMilliseconds + " threads=" + $ui.Threads.Count +
        " handles=" + $ui.HandleCount + " modules=" + $ui.Modules.Count)
}
Set-Location -LiteralPath $PSScriptRoot
function Report([string]$line) { Add-Content -LiteralPath .\result.txt -Value $line -Encoding UTF8 }
function Await-Test([scriptblock]$condition,[string]$description) {
    for ($attempt=0; $attempt -lt 170; $attempt++) {
        if (& $condition) { return }
        Start-Sleep -Milliseconds 100
    }
    if($null -ne $d) {
       Report ("Listener still present: " + ([bool](Get-NetTCPConnection -State Listen -LocalPort $port -OwningProcess $ui.Id -ErrorAction SilentlyContinue)))
       Report ("Control state " + $d.Read(12) + " - " + $d.Read(130) + " - paused enabled=" + $d.Enabled(32) + " - start enabled=" + $d.Enabled(140))
       if(!(Test-Path .\fixture-code.txt)) {$d.Picture("$PSScriptRoot\desktop.png")}
    }
    throw "Timeout $description"
}
if ((Test-Path .\fixture-code.txt) -or (Test-Path .\result.txt)) {throw 'Use a clean test directory'}
$ui=$null
$client=$null
try {
    Report 'Start test'
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Drawing;
using System.Text;
public sealed class FixtureDialog {
    readonly IntPtr window;
    readonly uint expected;
    [DllImport("user32.dll")] static extern IntPtr GetDlgItem(IntPtr w, int id);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint id);
    [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr w);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr w, IntPtr dc, uint flags);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr w, out Rectangle rect);
    [DllImport("user32.dll",EntryPoint="SendMessageW")] static extern IntPtr Send(IntPtr w,uint m,int a,int b);
    [DllImport("user32.dll",EntryPoint="SendMessageW",CharSet=CharSet.Unicode)] static extern IntPtr TextMessage(IntPtr w,uint m,int a,StringBuilder b);
    public FixtureDialog(IntPtr w,uint pid){window=w;expected=pid;Check(w);}
    void Check(IntPtr w) {
        uint id;
        if(w==IntPtr.Zero || GetWindowThreadProcessId(w,out id)==0 || id!=expected) throw new Exception("Wrong test window");
    }
    IntPtr Control(int id){
        Check(window);
        var c=GetDlgItem(window,id);
        Check(c);
        return c;
    }
    public string Read(int id){
        var b=new StringBuilder(1024);
        TextMessage(Control(id),13,1024,b);
        return b.ToString();
    }
    public void Loopback(int port){
        var c=Control(10);
        int count=Send(c,0x146,0,0).ToInt32();
        if(count<1) throw new Exception("no local IP");
        Send(c,0x14e,count-1,0);
        if(Read(10)!="127.0.0.1") throw new Exception("loopback required");
        // Simulate numeric typing in the actual port control independently of the IME.
        TextMessage(Control(110),12,0,new StringBuilder(32));
        foreach(char digit in port.ToString()) Send(Control(110),0x102,digit,1);
        if(Read(110)!=port.ToString()) throw new Exception("bad port");
    }
    public void Full(){
        if(Read(10)!="127.0.0.1" || !Enabled(40)) throw new Exception("not stopped");
        var c=Control(40);
        if(Send(c,0x146,0,0).ToInt32()!=2) throw new Exception("expected two modes");
        Send(c,0x14e,1,0);
        SendMessagePtr(window,0x111,65536+40,c);
    }
    [DllImport("user32.dll",EntryPoint="SendMessageW")] static extern IntPtr SendMessagePtr(IntPtr w,uint m,int a,IntPtr b);
    public bool Enabled(int id){return IsWindowEnabled(Control(id));}
    public void CheckNavigation(){
        Check(window);
        Rectangle initial;
        if(!GetClientRect(window,out initial) || initial.Width<=0 || initial.Height<=0)
            throw new Exception("Invalid main window size");
        // Home, connect, settings, back to home. Leave the fixture on settings.
        foreach(int page in new int[]{201,203,202,201,202}){
            Send(Control(page),0xf5,0,0);
            Rectangle current;
            if(!GetClientRect(window,out current) || current!=initial)
                throw new Exception("Window resized on navigation to "+page);
            if(IsWindowVisible(Control(219))!=(page==201) ||
               IsWindowVisible(Control(222))!=(page==203) ||
               IsWindowVisible(Control(110))!=(page==202))
                throw new Exception("Unexpected visible controls on page "+page);
        }
    }
    public void Press(int id){
        if(!Enabled(id) || Read(10)!="127.0.0.1") throw new Exception("not a loopback button");
        Send(Control(id),0xf5,0,0);
    }
    public void Picture(string path){
        Check(window);
        Rectangle rc;
        if(!GetClientRect(window,out rc)) throw new Exception("no client area");
        using(var b=new Bitmap(rc.Width,rc.Height)){
            using(var g=Graphics.FromImage(b)){
                var dc=g.GetHdc();
                try { if(!PrintWindow(window,dc,1)) throw new Exception("no image"); }
                finally { g.ReleaseHdc(dc); }
            }
            b.Save(path,System.Drawing.Imaging.ImageFormat.Png);
        }
    }
}
'@
    $listener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
    $listener.Start()
    $port=$listener.LocalEndpoint.Port
    $listener.Stop()
    $env:LAB_FIXTURE_PORT="$port"
    $env:LOCALAPPDATA=Join-Path $PSScriptRoot 'isolated-user'
    New-Item -ItemType Directory -Path $env:LOCALAPPDATA -ErrorAction Stop | Out-Null
    if(Test-Path .\stage-browser.ps1){
        $expected=(Get-Content .\sums | Where-Object {$_ -match '  extension\.toml$'}).Substring(0,64)
        & .\stage-browser.ps1 -Package $PSScriptRoot -ExpectedManifestSha256 $expected
    }
    $ui=Start-Process -FilePath "$PSScriptRoot\device-desk.exe" -WorkingDirectory $PSScriptRoot -PassThru
    Await-Test { $ui.Refresh(); $ui.MainWindowHandle -ne 0 } 'test dialog'
    $d=[FixtureDialog]::new($ui.MainWindowHandle,$ui.Id)
    $d.CheckNavigation()
    Report 'PASS stable main window size and page visibility'
    if ($d.Enabled(30) -or $d.Enabled(32) -or !$d.Enabled(10)) { throw 'Invalid initial state' }
    if ($d.Read(110) -ne '47321') {throw 'Unexpected port'}
    $d.Loopback($port)
    Report 'PASS dialog, addresses, one default port, no preapproval'
    if($IdleOnly -or $MeasureIdle) {
        Start-Sleep -Seconds 2
        Measure-IdleSample 'before'
    }
    $d.Press(140)
    Await-Test { $d.Read(130) -match '\S' -and $d.Enabled(32) -and !$d.Enabled(10) } 'wait for loopback'
    Start-Sleep -Milliseconds 300
    $d.Press(32)
    Report ("After pause " + $d.Read(12) + " " + $d.Enabled(32))
    Await-Test { $d.Enabled(10) } 'cancel waiting'
    Report 'PASS cancel'
    Start-Sleep -Milliseconds 800
    $ui.Refresh()
    Report "Idle working set $($ui.WorkingSet64) private $($ui.PrivateMemorySize64)"
    if($IdleOnly -or $MeasureIdle) {
        $timer=[Diagnostics.Stopwatch]::StartNew()
        foreach($at in 0,4,9,19,29,44,59) {
            $delay=1000*$at-[int]$timer.ElapsedMilliseconds
            if($delay -gt 0){Start-Sleep -Milliseconds $delay}
            Measure-IdleSample ("paused+" + $at)
        }
        if($IdleOnly) {
            $null=$ui.CloseMainWindow()
            Await-Test { $ui.HasExited } 'idle exit'
            Report 'PASS idle exit'
            return
        }
    }
    $d.Press(140)
    Await-Test { $d.Read(130) -match '\S' -and $d.Enabled(32) -and !$d.Enabled(10) } 'ready again'
    $client=Start-Process -FilePath "$PSScriptRoot\fixture.exe" -WorkingDirectory $PSScriptRoot -ArgumentList '--ignored --nocapture loopback_controller' -RedirectStandardOutput .\fixture.out -RedirectStandardError .\fixture.err -WindowStyle Hidden -PassThru
    $null=$client.Handle
    Await-Test { (Test-Path .\fixture-code.txt) -and $d.Enabled(30) } 'confirmation'
    $token=[IO.File]::ReadAllText("$PSScriptRoot\fixture-code.txt")
    if ($token -notmatch '^[0-9A-F]{4}(-[0-9A-F]{4}){7}$' -or !$d.Read(20).Contains($token)) {throw 'Different codes'}
    Report 'PASS matching local fixture code'
    $d.Press(30)
    Await-Test { Test-Path .\first-ok.txt } 'first local sample without duplicate prompt'
    Await-Test { $d.Enabled(30) -and !$d.Read(20).Contains($token) } 'approve a new connection'
    if (!$d.Enabled(45)) {throw 'Missing always allow'}
    $d.Press(45)
    Await-Test { Test-Path .\sample-ok.txt } 'second connection with shared approval'
    if ($d.Enabled(30) -or $d.Read(20).Contains($token)) {throw 'stale confirmation'}
    if ($d.Read(12) -notmatch 'SSH') {throw 'Missing SSH indication'}
    Report 'PASS SSH session indicator, approved session, received actual local sample'
    if(Test-Path .\focus-probe.exe){
        Await-Test { $d.Read(125).Contains('OmniHand fixture - scene') } 'auto-selected window label'
        Report 'PASS auto-selected application label without local choice'
    }
    if (!$d.Enabled(32)) {throw 'Cannot pause'}
    $d.Picture("$PSScriptRoot\desktop.png")
    $d.Press(32)
    Await-Test { $d.Enabled(10) -and $client.HasExited } 'stop all'
    $client.WaitForExit()
    $client.Refresh()
    if ($null -ne $client.ExitCode -and $client.ExitCode -ne 0) { throw "controller exit $($client.ExitCode)" }
    if ((Get-Content .\fixture.out -Raw) -notmatch 'test result: ok\. 1 passed; 0 failed') { throw 'Rust fixture did not pass' }
    Report "PASS Rust controller test, process exit $($client.ExitCode)"
    $listener.Start()
    $listener.Stop()
    Report 'PASS stop, loopback port released'
    Report "PASS one-button trust selected"
    $d.Press(41)
    New-Item -ItemType File -Path .\full-test -ErrorAction Stop | Out-Null
    $d.Press(140)
    Await-Test { $d.Enabled(32) } 'waiting for full mode'
    $null=$ui.CloseMainWindow()
    Await-Test { $ui.HasExited } 'exit before relaunch'
    $ui=Start-Process -FilePath "$PSScriptRoot\device-desk.exe" -WorkingDirectory $PSScriptRoot -PassThru
    Await-Test { $ui.Refresh(); $ui.MainWindowHandle -ne 0 } 'relaunch dialog'
    $d=[FixtureDialog]::new($ui.MainWindowHandle,$ui.Id)
    $d.CheckNavigation()
    Await-Test { $d.Enabled(32) -and $d.Read(10) -eq '127.0.0.1' -and $d.Read(110) -eq [string]$port } 'resume local port'
    Report 'PASS selected mode and loopback restored after relaunch'
    $client=Start-Process -FilePath "$PSScriptRoot\fixture.exe" -WorkingDirectory $PSScriptRoot -ArgumentList '--ignored --nocapture loopback_controller' -RedirectStandardOutput .\second.out -RedirectStandardError .\second.err -WindowStyle Hidden -PassThru
    $null=$client.Handle
    Await-Test { Test-Path .\full-ok.txt } 'full reconnect'
    if ($d.Enabled(30)) {throw 'Unexpected prompt'}
    $d.Press(32)
    Await-Test { $d.Enabled(10) -and $client.HasExited } 'pause full'
    if ((Get-Content .\second.out -Raw) -notmatch 'test result: ok\. 1 passed; 0 failed') {throw 'Full controller failed'}
    Report 'PASS full reconnect without prompt, missing log rejected'
    $d.Press(33)
    Await-Test { !(Test-Path .\isolated-user\DeviceLab\controller.v1) -and !(Test-Path .\isolated-user\DeviceLab\controller.access) } 'remove fixture permissions'
    Report 'PASS unpair and remove approval policy'
    $null=$ui.CloseMainWindow()
    Await-Test { $ui.HasExited } 'normal exit'
    Report 'PASS exit'
} catch {
    Report ("FAIL " + $_.Exception.Message + " " + $_.InvocationInfo.ScriptLineNumber)
} finally {
    foreach ($p in @($client,$ui)) {
        if ($null -ne $p -and !$p.HasExited) {
            $null=$p.CloseMainWindow()
            if (!$p.WaitForExit(3000)) { $p.Kill(); $p.WaitForExit() }
        }
    }
    Report 'DONE'
}
