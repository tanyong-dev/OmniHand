# Host-only provisioning. Get ExpectedManifestSha256 from a trusted build separately.
param([Parameter(Mandatory=$true)][string]$Package,
      [Parameter(Mandatory=$true)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$ExpectedManifestSha256)
$ErrorActionPreference='Stop'
$root=Join-Path $env:LOCALAPPDATA 'DeviceLab'
$id='device-lab.browser'
$catalog=Join-Path $root 'catalog'
$approved=Join-Path $root 'approved'
foreach($path in @($root,$catalog,$approved)){
    [IO.Directory]::CreateDirectory($path)|Out-Null
    if((Get-Item -LiteralPath $path).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Unexpected directory link'}
}
$dir=Join-Path $catalog $id
$pin=Join-Path $approved $id
if((Test-Path -LiteralPath $dir) -or (Test-Path -LiteralPath $pin)){throw 'Package or approval already exists'}
$manifest=Join-Path $Package 'extension.toml'
$bin=Join-Path $Package 'browser.exe'
if((Get-FileHash -LiteralPath $manifest).Hash -ne $ExpectedManifestSha256){throw 'Wrong manifest hash'}
New-Item -ItemType Directory -Path $dir -ErrorAction Stop|Out-Null
try {
    Copy-Item -LiteralPath $manifest,$bin -Destination $dir
    if((Get-FileHash -LiteralPath "$dir\extension.toml").Hash -ne $ExpectedManifestSha256){throw 'Manifest changed'}
    $file=[IO.File]::Open($pin,[IO.FileMode]::CreateNew)
    try {
        $data=[Text.Encoding]::ASCII.GetBytes($ExpectedManifestSha256.ToLowerInvariant())
        $file.Write($data,0,$data.Length)
    } finally {$file.Dispose()}
} catch {
    foreach($name in 'extension.toml','browser.exe'){
        if(Test-Path -LiteralPath "$dir\$name"){Remove-Item -LiteralPath "$dir\$name"}
    }
    [IO.Directory]::Delete($dir)
    throw
}
