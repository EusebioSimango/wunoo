# Tries the app on a Windows that nobody uses, such as a machine at GitHub: two of them on one
# computer pair and send something to each other. Pictures of the screen go to the folder "seen".
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
$top = Join-Path $env:RUNNER_TEMP 'wunoo-tries'
New-Item -ItemType Directory -Force $top, seen | Out-Null
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

function Shot($name) {
    $r = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $b = New-Object System.Drawing.Bitmap $r.Width, $r.Height
    [System.Drawing.Graphics]::FromImage($b).CopyFromScreen($r.Location, [System.Drawing.Point]::Empty, $r.Size)
    $b.Save("$PWD/seen/$name.png")
}

# One of the two, with a home of its own.
function As($who, [string[]]$what) {
    $env:WUNOO_HOME = "$top/$who"
    # Only a pipe makes the shell wait for a program with windows.
    $out = & $Exe @what 2>&1 | Out-String
    if ($LASTEXITCODE) { throw "$who, $what`: $out" }
    $out.Trim()
}
function State($who) { As $who status | ConvertFrom-Json }

function Until($what, [scriptblock]$is, $seconds = 30) {
    $end = (Get-Date).AddSeconds($seconds)
    while ($true) {
        try { if (& $is) { "ok: $what"; return } } catch { $last = $_ }
        if ((Get-Date) -gt $end) { Shot 'failed'; throw "not within $seconds s: $what. $last" }
        Start-Sleep -Milliseconds 300
    }
}

$all = @{}
try {
    foreach ($who in 'Anna', 'Ben') {
        New-Item -ItemType Directory -Force "$top/$who", "$top/$who-gets" | Out-Null
        @{ name = $who; download_dir = "$top/$who-gets" } | ConvertTo-Json | Set-Content -Encoding utf8NoBOM "$top/$who/settings.json"
        $env:WUNOO_HOME = "$top/$who"
        $env:WUNOO_LOG = 'info,wunoo=debug'
        $all[$who] = Start-Process $Exe -PassThru -RedirectStandardError "$PWD/seen/$who.log" -RedirectStandardOutput "$PWD/seen/$who.out"
        Until "$who is there" { State $who }
    }
    Start-Sleep 3
    Shot 'window'
    if ((As Anna pair) -notmatch '(wunoo://\S+?)''?\s') { throw 'no link to pair with' }
    Shot 'pairing'
    As Ben 'pair', $Matches[1] | Out-Null
    Until 'both see the code' { (State Anna).pairing.code -and (State Anna).pairing.code -eq (State Ben).pairing.code }
    Shot 'code'
    As Anna 'confirm', 'true' | Out-Null
    As Ben 'confirm', 'true' | Out-Null
    Until 'they know each other' { (State Anna).devices.name -contains 'Ben' -and (State Ben).devices.name -contains 'Anna' }
    Start-Sleep 2
    Shot 'paired'

    $big = "$top/a file, with ä and 👍.bin"
    $bytes = [byte[]]::new(50MB); [Random]::new(1).NextBytes($bytes); [IO.File]::WriteAllBytes($big, $bytes)
    As Anna 'send', $big, '--to', 'Ben' | Out-Null
    Until 'the file is there, and whole' {
        $f = Get-ChildItem "$top/Ben-gets" -Recurse -File | Where-Object Extension -eq '.bin'
        $f -and (Get-FileHash $f.FullName).Hash -eq (Get-FileHash $big).Hash
    }
    Start-Sleep 1
    Shot 'sent'

    # DeX needs Wi-Fi, which there is none of. It has to say so, and the app has to go on.
    try { As Anna display } catch { "display: $_" }
    Start-Sleep 5
    Shot 'display'
    "display: $((State Anna).display | ConvertTo-Json -Compress), $((State Anna).toast)"

    "memory, in MB: $($all.Values | ForEach-Object { $_.Refresh(); [int]($_.PrivateMemorySize64 / 1MB) })"
    $before = $all.Values | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds }
    Start-Sleep 10
    $n = 0
    $all.Values | ForEach-Object { $_.Refresh(); "at rest it takes $([int](($_.TotalProcessorTime.TotalMilliseconds - $before[$n]) / 100)) % of one core"; $n++ }

    foreach ($who in 'Anna', 'Ben') {
        As $who quit | Out-Null
        if (-not $all[$who].WaitForExit(10000)) { throw "$who does not end" }
        "ok: $who has ended"
    }
} finally {
    $all.Values | Where-Object { -not $_.HasExited } | Stop-Process -Force
    Remove-Item Env:WUNOO_HOME -ErrorAction SilentlyContinue
}
