$ErrorActionPreference = 'Stop'
try {
    $app = (Get-Process -Id @PID@).Path
    if (-not $app -or [IO.Path]::GetFileName($app) -ine 'device-desk.exe') { exit 2 }
    $interface = @(Get-NetAdapter -IncludeHidden | Where-Object { ([guid]$_.InterfaceGuid).ToString('N') -eq '@ADAPTER@' })
    if ($interface.Count -ne 1) { exit 3 }
    $alias = $interface[0].Name
    if ([System.Management.Automation.WildcardPattern]::ContainsWildcardCharacters($alias)) { exit 4 }
    $prefix = 'OmniHand-LAN-@ADAPTER@-@PORT@-'
    $extra = '@EXTRA@'
    foreach ($protocol in 'TCP','UDP') {
        $name = $prefix + $protocol
        $port = if ($protocol -eq 'TCP') { @PORT@ } else { 5353 }
        $existing = Get-NetFirewallRule -Name $name -PolicyStore PersistentStore -ErrorAction SilentlyContinue
        if ($existing) {
            if ($existing.Group -ne 'OmniHand LAN' -or ($existing | Get-NetFirewallApplicationFilter).Program -ine $app) { exit 5 }
            $existing | Remove-NetFirewallRule
        }
        if (@ALLOW@ -and ($protocol -eq 'TCP' -or @DISCOVER@)) {
            $sources = @('LocalSubnet')
            if ($protocol -eq 'TCP' -and $extra) { $sources += $extra }
            New-NetFirewallRule -Name $name -DisplayName ('OmniHand LAN ' + $protocol + ' ' + $port) -Group 'OmniHand LAN' -Direction Inbound -Action Allow -Enabled True -Program $app -InterfaceAlias $alias -Protocol $protocol -LocalPort $port -RemoteAddress $sources -EdgeTraversalPolicy Block -PolicyStore PersistentStore | Out-Null
        }
    }
    exit 0
} catch { exit 1 }
