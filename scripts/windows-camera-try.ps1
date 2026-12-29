# Tries the camera for all programs on a Windows 11 that nobody uses: makes it known, looks at it as
# another program does, and takes it away again. Needs an administrator.
param([string]$Built = 'target/debug')
$ErrorActionPreference = 'Stop'
Copy-Item "$Built/wunoo_camera.dll" "$Built/wunoo-camera.dll"
# Only a pipe makes the shell wait for a program with windows.
& "$Built/wunoo.exe" camera-for-all on 2>&1 | Out-Host
if ($LASTEXITCODE) { throw 'it cannot be made known' }
$key = 'HKLM:\Software\Classes\CLSID\{5D1C0B3E-8A47-4F6B-9A2C-57554E4F4F01}'
"it is at $((Get-ItemProperty "$key\InprocServer32").'(default)')"
try {
    cargo test --locked -p wunoo-desktop --bin wunoo -- --ignored --nocapture windows::webcam 2>&1 | Out-Host
    $failed = $LASTEXITCODE
    Get-Content C:\ProgramData\wunoo-camera.log -ErrorAction SilentlyContinue | Out-Host
    if ($failed) {
        Get-Service FrameServer, FrameServerMonitor | Format-Table Name, Status | Out-Host
        Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = (Get-Date).AddMinutes(-15) } -ErrorAction SilentlyContinue |
            Where-Object { $_.ProviderName -match 'Error|Frame' } | Select-Object -First 8 | Format-List TimeCreated, ProviderName, Message | Out-Host
        throw 'the camera does not work'
    }
} finally {
    & "$Built/wunoo.exe" camera-for-all off 2>&1 | Out-Host
    if (Test-Path $key) { throw 'it is still known' }
}
"ok: the camera works, and is gone again"
