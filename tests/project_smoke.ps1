# Run only in a dedicated, fresh Windows test workspace.
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
if ((Test-Path .\builds) -or (Test-Path .\result.txt) -or (Test-Path .\isolated-user)) {throw 'Use a fresh directory'}
$env:TEMP=$env:TMP=New-Item -ItemType Directory -Path "$PSScriptRoot\tmp" | Select-Object -ExpandProperty FullName
$env:LOCALAPPDATA=New-Item -ItemType Directory -Path "$PSScriptRoot\project-user" | Select-Object -ExpandProperty FullName
try {
    New-Item -ItemType Directory -Path .\builds | Out-Null
    Add-Type -ReferencedAssemblies System.Drawing,System.Windows.Forms -OutputAssembly "$PSScriptRoot\panel.exe" -OutputType WindowsApplication -TypeDefinition @'
using System;
using System.Drawing;
using System.Windows.Forms;
public class Probe : Button {
    int moves, left, right;
    string typed = "";
    bool held;
    void Pass(string name) {
        Console.WriteLine("probe "+name);
        Console.Out.Flush();
    }
    protected override void WndProc(ref Message m) {
        int wp=unchecked((int)m.WParam.ToInt64());
        int lp=unchecked((int)m.LParam.ToInt64());
        switch(m.Msg) {
            case 0x201: left++; moves=0; break;
            case 0x203: Pass("double"); break;
            case 0x204: right++; break;
            case 0x205: if(right==1) Pass("right"); break;
            case 0x20A: if((wp>>16)==-360) Pass("wheel"); return;
            case 0x200: if(wp==1) moves++; break;
            case 0x202:
                if(left==3 && moves==0) Pass("double");
                if(moves>=16 && (lp&65535)==140 && (lp>>16)==100) Pass("drag");
                break;
            case 0x102:
                typed+=(char)wp;
                if(typed=="\u5317\u672c\ud83d\ude80") Pass("text");
                return;
            case 0x100: held=wp==119; return;
            case 0x101:
                if(held && wp==119) {
                    Pass("key");
                    BackColor=Color.Red;
                    FlatAppearance.MouseOverBackColor=Color.Red;
                }
                return;
        }
        base.WndProc(ref m);
    }
}
public class LabPanel {
    [STAThread] public static void Main(){
        var form = new Form { Text="OmniHand - isolated test", ClientSize=new Size(400,240), TopMost=true, StartPosition=FormStartPosition.CenterScreen };
        var button = new Probe { Dock=DockStyle.Fill, FlatStyle=FlatStyle.Flat, BackColor=Color.Blue, ForeColor=Color.White, Text="OmniHand" };
        button.FlatAppearance.MouseOverBackColor=Color.Blue;
        button.Click += delegate {
            button.FlatAppearance.MouseOverBackColor=Color.LimeGreen;
            button.BackColor=Color.LimeGreen;
            Console.WriteLine("button received");
            Console.Out.Flush();
        };
        form.Controls.Add(button);
        form.Shown += delegate { form.Activate(); button.Focus(); };
        var timer=new Timer { Interval=30000 };
        timer.Tick += delegate { form.Close(); };
        timer.Start();
        Application.Run(form);
    }
}
'@
    Compress-Archive -LiteralPath .\panel.exe -DestinationPath .\builds\panel.zip
    $client=Start-Process -FilePath "$PSScriptRoot\fixture.exe" -WorkingDirectory $PSScriptRoot -ArgumentList '--ignored --nocapture project_win_fixture' -RedirectStandardOutput .\project.out -RedirectStandardError .\project.err -WindowStyle Hidden -PassThru
    $null=$client.Handle
    $client.WaitForExit()
    if ($client.ExitCode -ne 0 -or (Get-Content .\project.out -Raw) -notmatch 'test result: ok\. 1 passed; 0 failed') {throw "fixture exit $($client.ExitCode)"}
    'PASS project' | Set-Content .\project.txt
} catch {
    ("FAIL " + $_.Exception.Message + " " + $_.InvocationInfo.ScriptLineNumber) | Set-Content .\project.txt
}
& "$PSScriptRoot\desktop_smoke.ps1"
