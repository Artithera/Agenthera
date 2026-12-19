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
            if (-not [string]::IsNullOrWhiteSpace($TargetAction)) {
                if ($current.ControlType.ProgrammaticName -cne $ExpectedRole -or
                    [string]$current.Name -cne $ExpectedName -or
                    [string]$current.AutomationId -cne $ExpectedAutomationId) {
                    continue
                }
            }
            $name = $current.Name
            if ($null -eq $name) { $name = '' }
            $automationId = $current.AutomationId
            if ($null -eq $automationId) { $automationId = '' }
            $actionMethod = ''
            if (-not [string]::IsNullOrWhiteSpace($TargetAction)) {
                if ($TargetAction -eq 'Click') {
                    $pattern = $null
                    if ($element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
                        $pattern.Invoke()
                        $actionMethod = 'InvokePattern.Invoke'
                    }
                    elseif ($element.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
                        $pattern.Select()
                        $actionMethod = 'SelectionItemPattern.Select'
                    }
                    elseif ($element.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) {
                        $pattern.Toggle()
                        $actionMethod = 'TogglePattern.Toggle'
                    }
                    elseif ($element.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pattern)) {
                        if ($pattern.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Expanded) {
                            $pattern.Collapse()
                            $actionMethod = 'ExpandCollapsePattern.Collapse'
                        } else {
                            $pattern.Expand()
                            $actionMethod = 'ExpandCollapsePattern.Expand'
                        }
                    }
                    elseif ($element.TryGetCurrentPattern([System.Windows.Automation.LegacyIAccessiblePattern]::Pattern, [ref]$pattern)) {
                        $pattern.DoDefaultAction()
                        $actionMethod = 'LegacyIAccessiblePattern.DoDefaultAction'
                    }
                    else {
                        $element.SetFocus()
                        $actionMethod = 'SetFocus'
                    }
                }
                elseif ($TargetAction -eq 'SetValue') {
                    $pattern = $null
                    if ($element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
                        try {
                            if ($pattern.Current.IsReadOnly) { throw 'The target value is read-only.' }
                            $pattern.SetValue($TargetValue)
                            $actionMethod = 'ValuePattern.SetValue'
                        } catch {
                            $element.SetFocus()
                            $actionMethod = 'SetFocus'
                        }
                    } else {
                        $element.SetFocus()
                        $actionMethod = 'SetFocus'
                    }
                }
                elseif ($TargetAction -eq 'Focus') {
                    $element.SetFocus()
                    $actionMethod = 'SetFocus'
                }
                else {
                    throw 'Unsupported UI Automation target action.'
                }
            }
            $targets.Add([pscustomobject]@{
                id = $id; name = [string]$name; role = [string]$role
                automationId = [string]$automationId; actionMethod = $actionMethod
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
