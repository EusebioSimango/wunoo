# Tries the installer on a Windows that nobody uses, such as a machine at GitHub.
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = 'Stop'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$link = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Wunoo.lnk"
$app = "$env:LOCALAPPDATA\Programs\Wunoo"
$host_ = 'HKCU:\Software\Google\Chrome\NativeMessagingHosts\app.wunoo.host'

function Must($what, $is) { if ($is) { "ok: $what" } else { throw "not so: $what" } }
function Run($exe, [string[]]$with) {
    $p = Start-Process $exe -ArgumentList $with -PassThru
    if (-not $p.WaitForExit(90000)) { throw "$exe does not end" }
    Must "$(Split-Path -Leaf $exe) ends well" ($p.ExitCode -eq 0)
}

Run (Resolve-Path $Setup).Path '/VERYSILENT', '/SUPPRESSMSGBOXES'
Must 'it is there' (Test-Path "$app\wunoo.exe")
Must 'it is in the start menu' (Test-Path $link)
Must 'it starts with Windows' ((Get-ItemProperty $key).Wunoo -like "*wunoo.exe*--hidden")
Must 'browsers find it' (Test-Path (Get-ItemProperty $host_).'(default)')
$version = & "$app\wunoo.exe" --version | Out-String
Must "it says its version: $($version.Trim())" ($version -match '^wunoo \d')
Start-Process "$app\wunoo.exe" -ArgumentList '--hidden'
Start-Sleep 5
Must 'it runs' (Get-Process wunoo -ErrorAction SilentlyContinue)
if (Test-Path target/wunoo.apk) {
    $says = & "$app\wunoo.exe" status | Out-String | ConvertFrom-Json
    Must 'it has the app for phones' ($says.pairing.can_give -eq $true)
}
# Over the one that runs, as an update does.
Run (Resolve-Path $Setup).Path '/VERYSILENT', '/SUPPRESSMSGBOXES'
Run "$app\unins000.exe" '/VERYSILENT', '/SUPPRESSMSGBOXES'
Start-Sleep 3
Must 'nothing of it is left' (-not (Test-Path "$app\wunoo.exe") -and -not (Test-Path $link) -and -not (Get-ItemProperty $key).Wunoo -and -not (Test-Path $host_))
