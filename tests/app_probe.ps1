# Run in the new fixture directory before desktop_smoke.ps1.
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
New-Item -ItemType Directory -Path .\Applications | Out-Null
Add-Type -OutputAssembly "$PSScriptRoot\launch-probe.exe" -OutputType WindowsApplication -ReferencedAssemblies System.Windows.Forms,System.Drawing -TypeDefinition @'
using System;
using System.Windows.Forms;
class Probe {
    [STAThread]
    public static void Main() {
        foreach (var stage in new[]{"scene","launcher"}) {
            using (var f=new Form())
            using (var timer=new Timer()) {
                f.Text="OmniHand probe - "+stage;
                timer.Interval=20000;
                f.ClientSize=new System.Drawing.Size(1440,810);
                var clock=new Timer();
                clock.Interval=25;
                clock.Tick+=(s,e)=>{f.BackColor=System.Drawing.Color.FromArgb(34,108,80+DateTime.Now.Millisecond/10);};
                clock.Start();
                f.FormClosed+=(s,e)=>clock.Dispose();
                timer.Tick+=(s,e)=>f.Close();
                timer.Start();
                f.Shown+=(s,e)=>f.Activate();
                Application.Run(f);
            }
        }
    }
}
'@
$link=(New-Object -ComObject WScript.Shell).CreateShortcut("$PSScriptRoot\Applications\OmniHand launch probe.lnk")
$link.TargetPath="$PSScriptRoot\launch-probe.exe"
$link.Save()
