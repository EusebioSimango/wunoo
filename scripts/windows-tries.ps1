# Tries the app on a Windows that nobody uses, such as a machine at GitHub: two of them on one
# computer pair, send something to each other, and one sees the screen of the other. Pictures of all that
# go to the folder "seen".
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

# What a Windows that nobody has used yet puts over everything else.
# An open Start menu would also get all that is typed.
Get-Process WWAHost, UserOOBEBroker, CloudExperienceHostBroker, SearchHost, StartMenuExperienceHost -ErrorAction SilentlyContinue | Stop-Process -Force
function Note($when) { "$when, Ben has: $((Get-ChildItem "$top/Ben-has/Photos" -Force).Name -join ', ')" }

$all = @{}
try {
    foreach ($who in 'Anna', 'Ben') {
        if ($who -eq 'Ben') { "Anna has: $((Get-ChildItem "$top/Anna-has/Photos" -Force).Name -join ', ')" }
        New-Item -ItemType Directory -Force "$top/$who", "$top/$who-gets" | Out-Null
        # Each lets the other look through a folder, and change it.
        New-Item -ItemType Directory -Force "$top/$who-has/Photos" | Out-Null
        [IO.File]::WriteAllText("$top/$who-has/Photos/note.txt", "from $who")
        @{ name = $who; download_dir = "$top/$who-gets"; shared_folder = "$top/$who-has"; shared_changes = $true } | ConvertTo-Json | Set-Content -Encoding utf8NoBOM "$top/$who/settings.json"
        $env:WUNOO_HOME = "$top/$who"
        $env:WUNOO_LOG = 'info,wunoo=debug,wunoo::windows::mount=trace'
        $all[$who] = Start-Process $Exe -PassThru -RedirectStandardError "$PWD/seen/$who.log" -RedirectStandardOutput "$PWD/seen/$who.out"
        Until "$who is there" { State $who }
    }
    Note 'at first'
    Start-Sleep 3
    Shot 'window'
    if ((As Anna pair) -notmatch "(wunoo://[^'\s]+)") { throw 'no link to pair with' }
    Shot 'pairing'
    As Ben 'pair', $Matches[1] | Out-Null
    # Whoever has the link has seen it on the other one, so there is no code to compare.
    Until 'they know each other' { (State Anna).devices.name -contains 'Ben' -and (State Ben).devices.name -contains 'Anna' }
    Start-Sleep 2
    Shot 'paired'
    Note 'paired'

    # A shortcut, a few letters and Enter, with the keys of the keyboard, over what is in front.
    [System.Windows.Forms.SendKeys]::SendWait('^% ')
    Start-Sleep 2
    Shot 'type'
    [System.Windows.Forms.SendKeys]::SendWait('ring')
    Start-Sleep 1
    Shot 'type-ring'
    [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
    Until 'what is typed anywhere is done' { Select-String -Quiet 'wished for: Ring' "$PWD/seen/Anna.log", "$PWD/seen/Ben.log" }
    Start-Sleep 1
    Shot 'type-done'
    Note 'rung'
    foreach ($who in 'Anna', 'Ben') { As $who 'ring', '--off' | Out-Null }

    $big = "$top/a file, with ä and 👍.bin"
    $bytes = [byte[]]::new(50MB); [Random]::new(1).NextBytes($bytes); [IO.File]::WriteAllBytes($big, $bytes)
    As Anna 'send', $big, '--to', 'Ben' | Out-Null
    Until 'the file is there, and whole' {
        $f = Get-ChildItem "$top/Ben-gets" -Recurse -File | Where-Object Extension -eq '.bin'
        $f -and (Get-FileHash $f.FullName).Hash -eq (Get-FileHash $big).Hash
    }
    Start-Sleep 1
    Shot 'sent'
    Note 'sent'

    # The folders of Ben are in the Explorer of Anna.
    Copy-Item seen/paired.png "$top/Ben-has/Photos/"
    As Anna 'folders', 'Ben' | Out-Null
    $folders = "$top/Anna/Wunoo/Ben"
    Start-Sleep 2
    try { "directly: $([IO.File]::ReadAllText("$folders/Photos/note.txt"))" } catch { "directly: $_" }
    Get-ChildItem -Recurse "$top/Ben-has", $folders | Out-Host
    Until 'the folders of Ben are here' { (Get-Content -Raw "$folders/Photos/note.txt") -eq 'from Ben' }
    # Programs write in many ways, and each of them has to get there.
    $photos = (Resolve-Path "$folders/Photos").Path
    $ways = [ordered]@{
        'net.txt' = { [IO.File]::WriteAllText("$photos\net.txt", 'from Anna') }
        'new.txt' = { Set-Content -NoNewline -LiteralPath "$photos\new.txt" -Value 'from Anna' }
        'out.txt' = { 'from Anna' | Out-File -NoNewline -LiteralPath "$photos\out.txt" }
        'cmd.txt' = { cmd /c "echo from Anna> `"$photos\cmd.txt`"" }
        'copy.txt' = { Copy-Item "$top/Anna-has/Photos/note.txt" "$photos\copy.txt" }
    }
    foreach ($w in $ways.Keys) { & $ways[$w] | Out-Host }
    foreach ($w in $ways.Keys) { Until "$w is with Ben" { Test-Path "$top/Ben-has/Photos/$w" } }
    # This one leaves nothing there, and says nothing. Not even whoever watches the folder hears of it.
    $traced = "$top/traced.txt"; $Error.Clear()
    Trace-Command -Name LocationGlobber, PathResolution, FileSystemProvider, SessionState, CmdletProviderClasses -FilePath $traced -Option All -Expression { Set-Content -Path "$photos\path.txt" -Value 'from Anna' -Verbose }
    "with -Path: $((Get-ChildItem $photos -Force).Name -join ', '); errors: $($Error -join '; ')"
    "elsewhere: $((Get-ChildItem $top -Recurse -Force -Filter path.txt).FullName -join ', ')"
    if (Test-Path $traced) { Get-Content $traced | Where-Object { $_ -match 'path\.txt|rror|xception|exist' } | Select-Object -First 80 | ForEach-Object { $_.Trim() } }
    Until 'what is new in there is with Ben' { (Get-Content -Raw "$top/Ben-has/Photos/new.txt") -eq 'from Anna' }
    Start-Process explorer.exe (Resolve-Path "$folders/Photos").Path
    Start-Sleep 6
    Shot 'folders'
    (New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Quit() }
    As Anna 'folders', 'Ben', '--off' | Out-Null
    Until 'they are gone again, and nothing with Ben is' { -not (Test-Path $folders) -and (Test-Path "$top/Ben-has/Photos/new.txt") }

    # Files that were copied are pasted by Windows itself, which gets them from the other one. Both
    # see the same clipboard here, and it does not matter whose are pasted in the end.
    $copied = "$top/copied"; $to = "$top/pasted"
    New-Item -ItemType Directory -Force "$copied/within", $to | Out-Null
    Copy-Item $big "$copied/within/big.bin"; Set-Content "$copied/ä.txt" 'small'
    $what = @'
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Set-Clipboard -LiteralPath 'COPIED'
function Until($what, $is) {
    $end = (Get-Date).AddSeconds(60)
    while (-not (& $is)) {
        if ((Get-Date) -gt $end) { "not in time: $what"; Kinds; exit 1 }
        [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 100
    }
}
# Whoever puts something there waits for this program, which copied something before. So it may be in use.
function Kinds { try { [System.Windows.Forms.Clipboard]::GetDataObject().GetFormats() } catch { @('in use') } }
Until 'files to paste' { $f = Kinds; $f -contains 'FileGroupDescriptorW' -and $f -notcontains 'FileDrop' }
Start-Sleep 1
$t = Get-Date
(New-Object -ComObject Shell.Application).NameSpace('PASTED').Self.InvokeVerb('Paste')
Until 'all of them there' { (Get-Item 'PASTED\copied\within\big.bin' -ErrorAction SilentlyContinue).Length -eq 50MB -and (Test-Path 'PASTED\copied\*.txt') }
"pasted within $([int]((Get-Date) - $t).TotalMilliseconds) ms"
$end = (Get-Date).AddSeconds(2); while ((Get-Date) -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 50 }
'@
    $what = $what.Replace('COPIED', (Resolve-Path $copied).Path).Replace('PASTED', (Resolve-Path $to).Path)
    powershell -NoProfile -STA -EncodedCommand ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($what))) 2>&1 | Out-Host
    if ($LASTEXITCODE) { Shot 'failed'; throw 'what was copied could not be pasted' }
    if ((Get-FileHash "$to/copied/within/big.bin").Hash -ne (Get-FileHash $big).Hash) { throw 'what was pasted is not what was copied' }
    'ok: what was copied there can be pasted here'

    # Somebody drags a file out of a program that knows nothing of Wunoo, which has to notice it.
    [System.Windows.Forms.Cursor]::Position = '2,2'
    $what = @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Name Mouse -Namespace Tries -MemberDefinition '[DllImport("user32.dll")] public static extern void mouse_event(uint how, int x, int y, uint data, System.IntPtr more);'
$f = New-Object System.Windows.Forms.Form -Property @{ Width = 260; Height = 160; StartPosition = 'Manual'; Location = '300,300'; TopMost = $true; Text = 'Drags' }
$f.Add_MouseDown({
    $files = New-Object System.Collections.Specialized.StringCollection
    [void]$files.Add('FILE')
    $data = New-Object System.Windows.Forms.DataObject
    $data.SetFileDropList($files)
    "it ended with $($f.DoDragDrop($data, 'Copy'))"
    $f.Close()
})
$n = 0; $t = New-Object System.Windows.Forms.Timer -Property @{ Interval = 1000 }
$f.Add_Shown({ $f.Activate(); [System.Windows.Forms.Cursor]::Position = '430,400'; $t.Start() })
$t.Add_Tick({ $t.Stop(); [Tries.Mouse]::mouse_event(2, 0, 0, 0, 0) })
# Another thread moves the mouse, as this one is busy with the dragging.
$ps = [PowerShell]::Create().AddScript({
    param($m)
    Start-Sleep 4
    1..120 | ForEach-Object { $m::mouse_event(1, $(if ($_ % 2) { 3 } else { -2 }), 0, 0, 0); Start-Sleep -Milliseconds 20 }
    $m::mouse_event(4, 0, 0, 0, 0)
}).AddArgument([Tries.Mouse])
[void]$ps.BeginInvoke()
[System.Windows.Forms.Application]::Run($f)
'@
    $what = $what.Replace('FILE', (Resolve-Path $big).Path)
    powershell -NoProfile -STA -EncodedCommand ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($what))) 2>&1 | Out-Host
    Select-String 'the mouse belongs|somebody drags|nobody says' "$PWD/seen/Anna.log" | Select-Object -Last 8 | ForEach-Object { "drag: $($_.Line)" }
    Until 'Wunoo notices that a file is dragged' { Select-String -Quiet 'somebody drags files' "$PWD/seen/Anna.log" }

    # Anna shows her screen to Ben, who opens a window with it on that same screen. Something moves there,
    # and the pointer is out of the way: in that window it would move itself.
    [System.Windows.Forms.Cursor]::Position = '2,2'
    $what = @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object System.Windows.Forms.Form -Property @{ Width = 260; Height = 160; StartPosition = 'Manual'; Location = '10,560'; TopMost = $true; Text = 'Moves' }
$n = 0; $t = New-Object System.Windows.Forms.Timer -Property @{ Interval = 30 }
$t.Add_Tick({ $script:n++; $f.BackColor = [System.Drawing.Color]::FromArgb(($n * 9) % 256, 120, 200) }); $t.Start(); [System.Windows.Forms.Application]::Run($f)
'@
    $what = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($what))
    $moves = Start-Process pwsh -PassThru -NoNewWindow -ArgumentList '-NoProfile', '-EncodedCommand', $what
    $all['moves'] = $moves
    As Anna 'screen', '--to', 'Ben' | Out-Null
    Until 'Ben sees the screen of Anna' { (State Anna).screen_shown -contains 'Ben' }
    Until 'pictures of it come' { Select-String -Quiet 'screen: 60 pictures' "$PWD/seen/Anna.log" }
    Start-Sleep 5
    Shot 'screen'
    $all.Anna.Refresh(); $was = $all.Anna.TotalProcessorTime.TotalMilliseconds
    Start-Sleep 5
    $all.Anna.Refresh(); "showing it takes $([int](($all.Anna.TotalProcessorTime.TotalMilliseconds - $was) / 50)) % of one core"
    Select-String 'screen: 60 pictures|the long way|no video from|video is made by|does not make video|begin again|no more pictures|cannot follow' "$PWD/seen/Anna.log" | Select-Object -Last 8 | ForEach-Object { "screen: $($_.Line)" }
    As Anna 'screen', '--stop' | Out-Null
    Until 'it is no longer shown' { -not (State Anna).screen_shown }
    $moves | Stop-Process -Force; $all.Remove('moves')
    Start-Sleep 1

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
