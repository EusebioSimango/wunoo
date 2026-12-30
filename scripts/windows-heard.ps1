# What a screen reader finds on each page of the window of Wunoo with this process id. Fails if something that
# can be pressed or typed into has no name or cannot be used, or if a page cannot be opened that way.
param([Parameter(Mandatory)][int]$Id, [string]$List = 'heard.txt')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]; $T = [System.Windows.Automation.TreeScope]
$all = [System.Windows.Automation.Condition]::TrueCondition
$mine = New-Object System.Windows.Automation.PropertyCondition($A::ProcessIdProperty, $Id)
function Parts {
    foreach ($w in $A::RootElement.FindAll($T::Children, $mine)) {
        if ($w.Current.Name -eq 'Wunoo') { $w.FindAll($T::Descendants, $all) }
    }
}
$nameless = 0
$unreachable = @()
$dead = @()
foreach ($page in 'Now', 'Messages', 'Calls', 'Files', 'Devices', 'Settings') {
    # With something new on it, its name says how much.
    $tab = Parts | Where-Object { $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::TabItem -and $_.Current.Name -match "^$page(, |$)" } | Select-Object -First 1
    if (-not $tab) { throw "no way to the page $page" }
    # One of several, of which one is chosen.
    $tab.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Start-Sleep 2
    $lines = foreach ($e in Parts) {
        $c = $e.Current
        $kind = $c.ControlType.ProgrammaticName -replace 'ControlType\.', ''
        if ($kind -notin 'Button', 'CheckBox', 'Edit', 'RadioButton', 'Slider', 'TabItem', 'ListItem', 'ComboBox') { continue }
        # The buttons that Windows itself puts at the top of a window are reached in its own way.
        $does = $e.GetSupportedPatterns().ProgrammaticName -join ' '
        if (-not $c.Name) { $nameless++ }
        if (-not $does) { $dead += "$page, $kind $($c.Name)" }
        if (-not $c.IsKeyboardFocusable -and $c.IsEnabled -and $c.FrameworkId -ne 'Win32' -and -not $c.AutomationId.Contains('-')) { $unreachable += "$page, $kind $($c.Name)" }
        $on = $null
        $state = if ($e.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$on)) { $on.Current.ToggleState } elseif ($e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$on)) { if ($on.Current.IsSelected) { 'chosen' } }
        "  $kind | $(if ($c.Name) { $c.Name } else { 'NO NAME' }) | $state | $does"
    }
    "$page`: $(@($lines).Count) to press"
    "$page", $lines | Out-File -Append -Encoding utf8 $List
}
if ($unreachable) { "without the keys: $(($unreachable | Select-Object -Unique) -join '; ')" }
if ($dead) { throw "cannot be used: $($dead -join '; ')" }
if ($nameless) { throw "$nameless without a name, see $List" }
'ok: a screen reader finds a name for everything'
