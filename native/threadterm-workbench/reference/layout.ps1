param([Int64]$WindowHandle)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$root = [Windows.Automation.AutomationElement]::FromHandle([IntPtr]$WindowHandle)
$nodes = $root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
$layout = foreach ($node in $nodes) {
    $state = $node.Current
    $rect = $state.BoundingRectangle
    if (!$rect.IsEmpty -and $rect.Width -gt 0 -and $rect.Height -gt 0) {
        [pscustomobject]@{ id=$state.AutomationId; name=$state.Name; role=$state.ControlType.ProgrammaticName; enabled=$state.IsEnabled; x=$rect.X; y=$rect.Y; width=$rect.Width; height=$rect.Height }
    }
}
ConvertTo-Json -Compress -Depth 2 -InputObject @($layout)
