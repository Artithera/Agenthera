$ErrorActionPreference = 'Stop'
try {
    Add-Type -AssemblyName UIAutomationClient
    Add-Type -AssemblyName UIAutomationTypes
    $hwnd = [IntPtr]([Int64]$WindowHandle)
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
    if ($null -eq $root) { throw 'Windows UI Automation could not access the target window.' }

    $interactiveRoles = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    @(
        'ControlType.Button', 'ControlType.CheckBox', 'ControlType.RadioButton',
        'ControlType.ComboBox', 'ControlType.Hyperlink', 'ControlType.TabItem',
        'ControlType.MenuItem', 'ControlType.SplitButton', 'ControlType.ListItem',
        'ControlType.TreeItem', 'ControlType.DataItem', 'ControlType.Edit',
        'ControlType.Slider', 'ControlType.Spinner'
    ) | ForEach-Object { [void]$interactiveRoles.Add($_) }

    $elements = $root.FindAll(
        [System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.Condition]::TrueCondition
    )
    $targets = [System.Collections.Generic.List[object]]::new()
    foreach ($element in $elements) {
        try {
            $current = $element.Current
            if (-not $current.IsEnabled -or $current.IsOffscreen) { continue }
            $bounds = $current.BoundingRectangle
            if ($bounds.IsEmpty -or $bounds.Width -lt 3 -or $bounds.Height -lt 3) { continue }
            $role = $current.ControlType.ProgrammaticName
            if ([string]::IsNullOrWhiteSpace($TargetId)) {
                if (-not $interactiveRoles.Contains($role) -and -not $current.IsKeyboardFocusable) { continue }
            }
            $runtimeId = $element.GetRuntimeId()
            if ($null -eq $runtimeId -or $runtimeId.Length -eq 0) { continue }
            $id = ($runtimeId -join '.')
            if (-not [string]::IsNullOrWhiteSpace($TargetId) -and $id -cne $TargetId) { continue }
            $name = $current.Name
            if ($null -eq $name) { $name = '' }
            $automationId = $current.AutomationId
            if ($null -eq $automationId) { $automationId = '' }
            $targets.Add([pscustomobject]@{
                id = $id; name = [string]$name; role = [string]$role
                automationId = [string]$automationId
                x = [double]$bounds.X; y = [double]$bounds.Y
                width = [double]$bounds.Width; height = [double]$bounds.Height
            })
            if (-not [string]::IsNullOrWhiteSpace($TargetId) -or $targets.Count -ge $Maximum) { break }
        } catch { continue }
    }
    [Console]::Out.Write((ConvertTo-Json -InputObject @($targets.ToArray()) -Compress -Depth 4))
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
