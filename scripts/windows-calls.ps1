# Makes the package that says to Windows who wunoo-calls.exe is. There is nothing in it but that.
# It is signed on the computer where it is used, see crates/wunoo-calls/src/setup.rs.
param([string]$To = 'target/wunoo-calls.msix', [ValidateSet('x64', 'arm64')][string]$For = 'x64')
$ErrorActionPreference = 'Stop'
$tool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" | Sort-Object FullName | Select-Object -Last 1
$from = New-Item -ItemType Directory -Force (Join-Path ([IO.Path]::GetTempPath()) "wunoo-calls-$PID")
$says = Get-Content -Raw packaging/windows/calls/AppxManifest.xml
if (-not $says.Contains('ProcessorArchitecture="x64"')) { throw 'it says nothing of the processor' }
[IO.File]::WriteAllText("$from/AppxManifest.xml", $says.Replace('ProcessorArchitecture="x64"', "ProcessorArchitecture=`"$For`""))
Add-Type -AssemblyName System.Drawing
$small = New-Object System.Drawing.Bitmap ([System.Drawing.Icon]::new((Resolve-Path assets/wunoo.ico).Path, 256, 256).ToBitmap()), 150, 150
$small.Save("$from/logo.png")
# What the package names is not in it, but next to Wunoo.
& $tool.FullName pack /o /nv /d $from /p $To | Select-Object -Last 3
if ($LASTEXITCODE) { throw 'no package' }
Remove-Item -Recurse $from
