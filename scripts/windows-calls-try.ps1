# Tries on a Windows that nobody uses whether wunoo-calls.exe can be given its name. There is no
# phone and mostly no Bluetooth, so no call comes.
param([Parameter(Mandatory)][string]$Dir)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path "$Dir/wunoo-calls.exe").Path
function Must($what, $is) { if ($is) { "ok: $what" } else { throw "not so: $what" } }
function Ask([string[]]$with) {
    $i = [Diagnostics.ProcessStartInfo]::new($exe)
    $with | ForEach-Object { $i.ArgumentList.Add($_) }
    $i.RedirectStandardOutput = $i.RedirectStandardError = $i.RedirectStandardInput = $true
    $p = [Diagnostics.Process]::Start($i)
    $p.StandardInput.Close()
    if (-not $p.WaitForExit(90000)) { $p.Kill(); throw "$with does not end" }
    "$($p.StandardOutput.ReadToEnd())$($p.StandardError.ReadToEnd())exit $($p.ExitCode)".Trim()
}
$keys = { (Get-ChildItem "$env:APPDATA\Microsoft\Crypto\Keys", "$env:ProgramData\Microsoft\Crypto\Keys" -Force -ErrorAction SilentlyContinue).Count }
$before = & $keys
"without a name: $(Ask talk, Anna)"
Must 'it needs its name' ((Ask talk, Anna) -match 'Set up calls')
"trust: $($r = Ask trust; $r)"; Must 'it is trusted' ($r -match 'exit 0')
"trust again: $($r = Ask trust; $r)"; Must 'a second time is no harm' ($r -match 'exit 0')
$certs = @(Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object Subject -eq 'CN=Wunoo on this computer')
Must 'one certificate, without its key' ($certs.Count -eq 1 -and -not $certs[0].HasPrivateKey)
Must 'the key is gone' ((& $keys) -eq $before)
"signed: $((Get-AuthenticodeSignature "$Dir/wunoo-calls-signed.msix").Status)"
"register: $($r = Ask register; $r)"; Must 'Windows takes the package' ($r -match 'exit 0')
Get-AppxPackage Wunoo.Calls | Format-List PackageFullName, Status, SignatureKind, InstallLocation | Out-String
"with a name: $($r = Ask talk, Anna; $r)"
Must 'it has its name now' ($r -notmatch 'Set up calls')
"look: $(Ask look, Anna)"
"leave: $(Ask leave)"
# It is ended by that itself, and Windows goes on alone.
"forget: $(Ask forget)"
foreach ($i in 1..60) { if (-not (Get-AppxPackage Wunoo.Calls)) { break }; Start-Sleep -Milliseconds 500 }
"gone after $($i / 2) s"; Must 'and it can be taken away' (-not (Get-AppxPackage Wunoo.Calls))
$certs | Remove-Item
