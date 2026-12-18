function Wait-LauncherSize {
    param([IntPtr]$Window, [int]$Width, [int]$Height)
    Wait-ForValue "launcher client area of ${Width}x${Height} logical pixels" {
        $size = [RuneShot.Verification.Native]::Client($Window)
        $scale = [RuneShot.Verification.Native]::GetDpiForWindow($Window) / 96.0
        if ([Math]::Abs($size.Width - $Width * $scale) -le 1 -and
            [Math]::Abs($size.Height - $Height * $scale) -le 1) { $size }
    }
}

function Test-LauncherSettings {
    param($Session)
    Add-Type -AssemblyName System.Windows.Forms
    $app = $Session.App
    $button = [Windows.Automation.ControlType]::Button
    if (@(Get-AppWindows $app).Count) {
        throw 'The verification app opened a window before tray activation.'
    }
    # Open Settings before the launcher has ever had a native window.
    $null = Wait-ForValue 'the ReClip tray menu' { [RuneShot.Verification.Native]::ActivateTray($app.Id, $true) }
    $null = Wait-ForValue 'Settings in the tray menu' { [RuneShot.Verification.Native]::ClickTrayItem($app.Id, 'Settings…') }
    $null = Wait-Control $app 'Back' $button
    $first = [IntPtr](Get-AppWindows $app | Select-Object -First 1).Current.NativeWindowHandle
    $traySize = Wait-LauncherSize $first 800 560
    Press-Control $app 'Back' $button
    $null = Wait-LauncherSize $first 400 300
    $null = Wait-ForValue 'the ReClip tray callback' { [RuneShot.Verification.Native]::ActivateTray($app.Id) }
    $settings = Wait-Control $app 'Settings' $button
    $window = [IntPtr](Get-AppWindows $app | Select-Object -First 1).Current.NativeWindowHandle
    $compact = Wait-LauncherSize $window 400 300
    [RuneShot.Verification.Native]::Focus($window)

    Press-Control $app 'Window' ([Windows.Automation.ControlType]::RadioButton)
    $null = Wait-LauncherSize $window 400 300
    Click-Control $app $settings
    $back = Wait-Control $app 'Back' $button
    $null = Wait-Control $app 'Images'
    if ($window -ne [IntPtr](Get-AppWindows $app | Select-Object -First 1).Current.NativeWindowHandle) {
        throw 'Settings opened in a different window.'
    }
    $expanded = Wait-LauncherSize $window 800 560

    $null = [RuneShot.Verification.Native]::Drag($window, $false, -160, $false)
    $null = [RuneShot.Verification.Native]::Drag($window, $true, -160, $false)
    $null = Wait-LauncherSize $window 800 560
    $null = [RuneShot.Verification.Native]::Drag($window, $false, 100, $false)
    Click-Control $app $back
    $null = Wait-LauncherSize $window 400 300
    $null = Wait-ForValue 'keyboard focus on the launcher Settings button' {
        $control = Find-Control $app 'Settings' $button
        $control -and $control.Current.HasKeyboardFocus
    }

    $scale = [RuneShot.Verification.Native]::GetDpiForWindow($window) / 96.0
    $null = [RuneShot.Verification.Native]::Drag($window, $false, [int](500 * $scale), $false)
    $null = Wait-LauncherSize $window 900 300
    $settings = Wait-Control $app 'Settings' $button
    [RuneShot.Verification.Native]::Focus($window)
    $settings.SetFocus()
    [Windows.Forms.SendKeys]::SendWait('{ENTER}')
    $null = Wait-Control $app 'Back' $button
    $null = Wait-LauncherSize $window 900 560
    [Windows.Forms.SendKeys]::SendWait('{ESC}')
    $null = Wait-Control $app 'Settings' $button
    $null = Wait-LauncherSize $window 900 300

    [RuneShot.Verification.Native]::RequestMaximized($app.Id, $window, $true)
    $null = Wait-ForValue 'the maximized launcher' { [RuneShot.Verification.Native]::IsZoomed($window) }
    Press-Control $app 'Settings' $button
    $null = Wait-Control $app 'Back' $button
    if (![RuneShot.Verification.Native]::IsZoomed($window)) { throw 'Opening Settings restored the maximized window.' }
    Press-Control $app 'Back' $button
    $null = Wait-Control $app 'Settings' $button
    if (![RuneShot.Verification.Native]::IsZoomed($window)) { throw 'Closing Settings restored the maximized window.' }

    Press-Control $app 'Settings' $button
    $null = Wait-Control $app 'Back' $button
    [RuneShot.Verification.Native]::RequestMaximized($app.Id, $window, $false)
    $null = Wait-LauncherSize $window 900 560
    Press-Control $app 'Back' $button
    $null = Wait-LauncherSize $window 900 300

    $monitorDpis = [Collections.Generic.List[uint32]]::new()
    foreach ($display in [Windows.Forms.Screen]::AllScreens) {
        $area = $display.WorkingArea
        [RuneShot.Verification.Native]::MoveOwnedWindow($app.Id, $window, ($area.Left + 16), ($area.Top + 16))
        $null = Wait-ForValue "the launcher on $($display.DeviceName)" {
            [Windows.Forms.Screen]::FromHandle($window).DeviceName -eq $display.DeviceName
        }
        $dpi = [RuneShot.Verification.Native]::GetDpiForWindow($window)
        $monitorDpis.Add($dpi)
        $scale = $dpi / 96.0
        $delta = [int](400 * $scale) - [RuneShot.Verification.Native]::Client($window).Width
        if ($delta -lt -1) {
            $null = [RuneShot.Verification.Native]::Drag($window, $false, $delta, $false)
        }
        $null = Wait-LauncherSize $window 400 300
        $client = [RuneShot.Verification.Native]::Client($window)
        $outer = [RuneShot.Verification.Native]::Outer($window)
        [RuneShot.Verification.Native]::MoveOwnedWindow(
            $app.Id, $window, ($area.Right - $outer.Width - 2), ($area.Bottom - $outer.Height - 2))
        Press-Control $app 'Settings' $button
        $null = Wait-Control $app 'Back' $button
        $expectedWidth = [Math]::Min(800, [Math]::Floor(($area.Width - $outer.Width + $client.Width) / $scale))
        $expectedHeight = [Math]::Min(560, [Math]::Floor(($area.Height - $outer.Height + $client.Height) / $scale))
        $null = Wait-LauncherSize $window $expectedWidth $expectedHeight
        $bounds = [RuneShot.Verification.Native]::Outer($window)
        if ($bounds.Left -lt $area.Left -or $bounds.Top -lt $area.Top -or
            $bounds.Right -gt $area.Right -or $bounds.Bottom -gt $area.Bottom -or
            [Windows.Forms.Screen]::FromHandle($window).DeviceName -ne $display.DeviceName) {
            throw "Settings left the usable area of $($display.DeviceName)."
        }
        Press-Control $app 'Back' $button
        $null = Wait-LauncherSize $window 400 300
    }

    Press-Control $app 'Settings' $button
    $null = Wait-Control $app 'Back' $button
    if (!$app.CloseMainWindow()) { throw 'Could not close the launcher while Settings was open.' }
    $null = Wait-ForValue 'the launcher to close' { !@(Get-AppWindows $app).Count }
    $null = Wait-ForValue 'the ReClip tray callback after close' { [RuneShot.Verification.Native]::ActivateTray($app.Id) }
    $null = Wait-Control $app 'Settings' $button
    $reopened = [IntPtr](Get-AppWindows $app | Select-Object -First 1).Current.NativeWindowHandle
    $null = Wait-LauncherSize $reopened 400 300
    Press-Control $app 'Settings' $button
    $null = Wait-Control $app 'Back' $button
    if ($reopened -eq $window) { throw 'The test did not exercise recreation of the native launcher.' }

    [pscustomobject]@{
        traySettingsClientPixels = @($traySize.Width, $traySize.Height)
        compactClientPixels = @($compact.Width, $compact.Height)
        expandedClientPixels = @($expanded.Width, $expanded.Height)
        testedMonitorDpi = @($monitorDpis)
        recreatedWindow = $true
    }
}

function Get-EditorWindow {
    param([Diagnostics.Process]$App)
    $null = Wait-Control $App 'Fit canvas'
    $window = Get-AppWindows $App | Where-Object {
        $_.Current.NativeWindowHandle -and $_.Current.BoundingRectangle.Width -ge 800
    } | Select-Object -First 1
    if (!$window) { throw 'The resized editor needs a visible client at least 800 physical pixels wide.' }
    [IntPtr]$window.Current.NativeWindowHandle
}

function Assert-Resize {
    param([IntPtr]$Window, $Gesture, [bool]$SampleEdge)
    $before = [RuneShot.Verification.Native]::Client($Window)
    $result = [RuneShot.Verification.Native]::Drag($Window, $Gesture.Bottom, $Gesture.Delta, $SampleEdge)
    $width = $before.Width + $(if ($Gesture.Bottom) { 0 } else { $Gesture.Delta })
    $height = $before.Height + $(if ($Gesture.Bottom) { $Gesture.Delta } else { 0 })
    Write-Host ('  {0}: {1}x{2} to {3}x{4} ({5} distinct sizes)' -f
        $Gesture.Name, $before.Width, $before.Height, $result.Width, $result.Height, $result.DistinctSizes)
    if ($result.Width -ne $width -or $result.Height -ne $height -or $result.DistinctSizes -lt 3) {
        throw "The native sizing gesture did not reach the expected client size of ${width}x$height."
    }
    [pscustomobject]@{
        gesture = $Gesture.Name
        width = $result.Width
        height = $result.Height
        distinctSizes = $result.DistinctSizes
        edgeSamples = $result.Samples
        blackSamples = $result.BlackSamples
        longestBlackMs = [Math]::Round($result.LongestBlackMs, 1)
    }
}

$script:resizeGestures = @(
    @{ Name = 'vertical shrink'; Bottom = $true; Delta = -128 }
    @{ Name = 'horizontal shrink'; Bottom = $false; Delta = -128 }
    @{ Name = 'vertical grow'; Bottom = $true; Delta = 128 }
    @{ Name = 'horizontal grow'; Bottom = $false; Delta = 128 }
)

function Test-Resize {
    param($Session)
    $window = Get-EditorWindow $Session.App
    [RuneShot.Verification.Native]::Focus($window)
    Start-Sleep -Milliseconds 600
    $gestures = foreach ($gesture in $script:resizeGestures) {
        $result = Assert-Resize $window $gesture $true
        Start-Sleep -Milliseconds 160
        $status = Wait-Control $Session.App 'Fit canvas'
        $bounds = $status.Current.BoundingRectangle
        $size = [RuneShot.Verification.Native]::Client($window)
        $origin = [RuneShot.Verification.Native]::Screen($window, [RuneShot.Verification.Native+Point]::new(0, 0))
        $statusGap = $origin.Y + $size.Height - $bounds.Bottom
        if ($statusGap -lt -1 -or $statusGap -gt 16) {
            throw "The status bar did not settle at the new client bottom. Measured gap: $statusGap px."
        }
        $color = [RuneShot.Verification.Native]::ClientPixel($window,
            [RuneShot.Verification.Native+Point]::new($size.Width - 16, $size.Height - 5))
        if ([RuneShot.Verification.Native]::IsBlack($color)) { throw 'The settled client still has a black remainder.' }
        if ($result.edgeSamples -eq 0) { throw 'The test could not sample the moving client edge.' }
        if ($result.longestBlackMs -gt $BlackBandBudgetMs) {
            throw "Sustained black edge detected for $($result.longestBlackMs) ms."
        }
        $result
    }
    Save-DesktopEvidence $window (Join-Path $Session.Directory 'resized-editor.png')
    $trace = Join-Path $Session.Directory 'frames.jsonl'
    $idleFrames = $null
    if ((Test-Path -LiteralPath $trace) -and (Get-Item -LiteralPath $trace).Length -gt 0) {
        Start-Sleep -Milliseconds 650
        $begin = @(Get-Content -LiteralPath $trace).Count
        Start-Sleep -Milliseconds 1000
        $idleFrames = @(Get-Content -LiteralPath $trace).Count - $begin
        Write-Host "  Settled idle frames over 1 second: $idleFrames"
        if ($idleFrames -ne 0) { throw "The editor emitted $idleFrames frames while idle after resize." }
    }
    $samples = @($gestures)
    [pscustomobject]@{ gestures = $samples; blackBudgetMs = $BlackBandBudgetMs; idleFrames = $idleFrames }
}

function Test-Hover {
    param($Session)
    $window = Get-EditorWindow $Session.App
    [RuneShot.Verification.Native]::Focus($window)
    $origin = [RuneShot.Verification.Native]::Screen($window, [RuneShot.Verification.Native+Point]::new(0, 0))
    $buttons = foreach ($name in @('New capture', 'Select', 'Pen')) {
        $bounds = (Wait-Control $Session.App $name ([Windows.Automation.ControlType]::Button)).Current.BoundingRectangle
        if ($bounds.IsEmpty -or $bounds.Width -lt 20) { throw "Hover control $name has no usable hit area." }
        [pscustomobject]@{
            Name = $name
            Point = [RuneShot.Verification.Native+Point]::new(
                [int]($bounds.Left + 5 - $origin.X), [int]($bounds.Top + $bounds.Height / 2 - $origin.Y))
            Bounds = [RuneShot.Verification.Native+Rect]::new(
                [int]($bounds.Left - $origin.X), [int]($bounds.Top - $origin.Y),
                [int]($bounds.Right - $origin.X), [int]($bounds.Bottom - $origin.Y))
        }
    }
    [RuneShot.Verification.Native]::Move(
        [RuneShot.Verification.Native]::Screen($window, [RuneShot.Verification.Native+Point]::new(300, 140)))
    Start-Sleep -Milliseconds 250
    $phases = @(@{ Name = 'baseline' }) + $script:resizeGestures
    $samples = foreach ($phase in $phases) {
        if ($phase.Name -ne 'baseline') { $null = Assert-Resize $window $phase $false }
        for ($i = 0; $i -lt $buttons.Count; $i++) {
            $button = $buttons[$i]
            $dwell = if ($i -eq $buttons.Count - 1) { 1000 } else { [Math]::Max(150, $HoverBudgetMs + 15) }
            $sample = [RuneShot.Verification.Native]::Hover($window, $button.Point, $button.Bounds, $dwell)
            $elapsed = [Math]::Round($sample.Milliseconds, 1)
            Write-Host "  $($phase.Name) / $($button.Name): $elapsed ms"
            if ($sample.Milliseconds -lt 0 -or $sample.Milliseconds -gt $HoverBudgetMs -or
                $sample.Before -eq $sample.Visible) {
                throw "Hover did not settle within $HoverBudgetMs ms on '$($button.Name)' after $($phase.Name)."
            }
            [pscustomobject]@{ phase = $phase.Name; button = $button.Name; milliseconds = $elapsed }
        }
    }
    [pscustomobject]@{ samples = @($samples); budgetMs = $HoverBudgetMs }
}

function Test-Editor {
    param($Session, $Fixture)
    $app = $Session.App
    Press-Control $app 'Settings' ([Windows.Automation.ControlType]::Button)
    Press-Control $app 'Capture' ([Windows.Automation.ControlType]::TabItem)
    Set-CaptureFeedbackChoice $app 'settings-screenshot-editor'
    Press-Control $app 'Back'
    Start-WindowCapture $Session $Fixture
    $null = Wait-Control $app 'Fit' ([Windows.Automation.ControlType]::Text)
    if (Find-Control $app 'Open screenshot in ReClip') {
        throw 'A preview appeared with the Open editor capture preference selected.'
    }
    Press-Control $app 'Zoom in'
    $null = Wait-ForValue 'zoom to leave Fit' {
        !(Find-Control $app 'Fit' ([Windows.Automation.ControlType]::Text))
    }
    Press-Control $app 'Fit canvas'
    $null = Wait-Control $app 'Fit' ([Windows.Automation.ControlType]::Text)
    Press-Control $app 'Layers'
    $null = Wait-Control $app 'Layers inspector'
    Write-WindowTree $app (Join-Path $Session.Directory 'editor-uia.json')
    [pscustomobject]@{ opensEditorImmediately = $true; zoomIn = $true; fit = $true; layers = $true }
}

function Set-CaptureFeedbackChoice {
    param([Diagnostics.Process]$App, [string]$Id)
    $condition = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::AutomationIdProperty, $Id)
    $null = Wait-ForValue "capture feedback option $Id to be selected" {
        foreach ($window in (Get-AppWindows $App)) {
            $choice = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
            if ($choice) {
                $selection = $choice.GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern)
                if ($selection.Current.IsSelected) { return $true }
                $selection.Select()
                return
            }
        }
    }
}

function Set-TestToggle {
    param([Diagnostics.Process]$App, [string]$Name, [Windows.Automation.ToggleState]$Expected)
    $null = Wait-ForValue "$Name to be $Expected" {
        $toggle = Find-Control $App $Name ([Windows.Automation.ControlType]::CheckBox)
        if (!$toggle) { return }
        $pattern = $toggle.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
        if ($pattern.Current.ToggleState -eq $Expected) { return $true }
        $pattern.Toggle()
    }
}

function Start-WindowCapture {
    param($Session, $Fixture, [switch]$Video)
    $app = $Session.App
    $null = Wait-Control $app 'Window' ([Windows.Automation.ControlType]::RadioButton)
    $launcher = Get-AppWindows $app | Where-Object { $_.Current.NativeWindowHandle } | Select-Object -First 1
    [RuneShot.Verification.Native]::Focus([IntPtr]$launcher.Current.NativeWindowHandle)
    $null = Wait-ForValue 'Window capture mode to be selected' {
        $choice = Find-Control $app 'Window' ([Windows.Automation.ControlType]::RadioButton)
        if (!$choice) { return }
        $selection = $null
        if ($choice.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$selection) -and
            $selection.Current.IsSelected) { return $true }
        Invoke-Control $app $choice
    }
    $action = if ($Video) { 'New recording' } else { 'New screenshot' }
    Write-Host "  Opening selector for $($Fixture.Title)."
    Click-Control $app (Wait-Control $app $action)
    $name = 'Select window ' + $Fixture.Title
    $candidate = Wait-Control $app $name -Seconds 18
    if ([RuneShot.Verification.Native]::Owner($Fixture.Hwnd) -ne $Fixture.Process.Id) {
        throw 'The capture fixture HWND no longer belongs to the expected process.'
    }
    Invoke-Control $app $candidate
}

function Wait-OutputFile {
    param([string]$Directory, [string]$Extension)
    Wait-ForValue "the published $Extension file under $Directory" {
        if (Test-Path -LiteralPath $Directory) {
            Get-ChildItem -LiteralPath $Directory -Filter "*.$Extension" -File |
                Where-Object Length -gt 1000 | Select-Object -First 1
        }
    } 28
}

function Assert-FixtureImage {
    param([string]$Path, $Fixture, [int]$Tolerance)
    $expected = [RuneShot.Verification.Native]::Client($Fixture.Hwnd)
    $bitmap = [Drawing.Bitmap]::new($Path)
    try {
        if ($bitmap.Width -lt $expected.Width * 0.9 -or $bitmap.Width -gt $expected.Width * 1.15 -or
            $bitmap.Height -lt $expected.Height * 0.9 -or $bitmap.Height -gt $expected.Height * 1.3) {
            throw "Unexpected output dimensions $($bitmap.Width)x$($bitmap.Height) for the owned fixture."
        }
        $center = $bitmap.GetPixel([int]($bitmap.Width / 2), [int]($bitmap.Height / 2))
        if ([Math]::Abs($center.R - 24) -gt $Tolerance -or [Math]::Abs($center.G - 48) -gt $Tolerance -or
            [Math]::Abs($center.B - 68) -gt $Tolerance) {
            throw "The output did not contain the fixture's expected blue background. Center was $center."
        }
        [pscustomobject]@{ width = $bitmap.Width; height = $bitmap.Height; path = $Path }
    } finally {
        $bitmap.Dispose()
    }
}

function Assert-CapturePreviewDisplay {
    param([Diagnostics.Process]$App, [string]$ExpectedDisplay)
    Wait-ForValue "the preview on $ExpectedDisplay" {
        $window = Get-AppWindows $App | Where-Object { $_.Current.Name -eq 'ReClip capture preview' } |
            Select-Object -First 1
        if ($window -and [Windows.Forms.Screen]::FromHandle([IntPtr]$window.Current.NativeWindowHandle).DeviceName -eq $ExpectedDisplay) {
            $window
        }
    } 2
}

function Test-Screenshot {
    param($Session, $Fixture)
    Add-Type -AssemblyName System.Windows.Forms
    $app = $Session.App
    $previewName = 'Open screenshot in ReClip'
    $editorName = 'Captured screenshot pixels'
    $primaryDisplay = [Windows.Forms.Screen]::PrimaryScreen.DeviceName
    $captureDisplay = [Windows.Forms.Screen]::FromHandle($Fixture.Hwnd).DeviceName
    $multipleDisplays = [Windows.Forms.Screen]::AllScreens.Count -gt 1
    if ($multipleDisplays -and $captureDisplay -eq $primaryDisplay) {
        throw 'The screenshot fixture must be on a secondary display to exercise both preview settings.'
    }

    # Confirming a capture closes the launcher. Each preview exit path needs a fresh launcher.
    foreach ($action in @('dismiss', 'expire', 'silent')) {
        $directory = (New-Item -ItemType Directory -Path (Join-Path $Session.Directory $action)).FullName
        $previewSession = New-DesktopSession $Session.Executable $directory
        try {
            Confirm-TestOutputProfile $previewSession
            $previewApp = $previewSession.App
            Press-Control $previewApp 'Settings' ([Windows.Automation.ControlType]::Button)
            if ($action -ne 'expire') {
                Press-Control $previewApp 'Images' ([Windows.Automation.ControlType]::TabItem)
                Set-TestToggle $previewApp 'Autosave screenshots and edits' On
            }
            Press-Control $previewApp 'Capture' ([Windows.Automation.ControlType]::TabItem)
            if ($action -eq 'dismiss' -and $multipleDisplays) {
                Set-CaptureFeedbackChoice $previewApp 'settings-preview-primary-display'
            } elseif ($action -eq 'expire') {
                $slider = Wait-Control $previewApp 'Preview duration in seconds'
                $slider.GetCurrentPattern([Windows.Automation.RangeValuePattern]::Pattern).SetValue(2)
            } elseif ($action -eq 'silent') {
                Set-CaptureFeedbackChoice $previewApp 'settings-screenshot-none'
                Set-TestToggle $previewApp 'Copy screenshots to clipboard' Off
                Set-TestToggle $previewApp 'Screenshot notification sound' Off
            }
            Press-Control $previewApp 'Back'
            $sequence = [RuneShot.Verification.Native]::GetClipboardSequenceNumber()
            Start-WindowCapture $previewSession $Fixture
            if ($action -eq 'silent') {
                $original = Wait-OutputFile (Join-Path $previewSession.Profile 'Pictures\ReClip') 'png'
                $null = Assert-FixtureImage $original.FullName $Fixture 2
                if ((Find-Control $previewApp $previewName) -or (Find-Control $previewApp $editorName)) {
                    throw 'A capture window appeared in No feedback mode.'
                }
                if ([RuneShot.Verification.Native]::GetClipboardSequenceNumber() -ne $sequence) {
                    throw 'The clipboard changed with screenshot clipboard copy switched off.'
                }
                continue
            }
            $null = Wait-Control $previewApp $previewName
            if ($action -eq 'dismiss') {
                $null = Assert-CapturePreviewDisplay $previewApp $primaryDisplay
                Click-Control $previewApp (Wait-Control $previewApp 'Dismiss screenshot preview')
                $null = Wait-ForValue 'the preview to close when dismissed' { !(Find-Control $previewApp $previewName) } 2
                $original = Wait-OutputFile (Join-Path $previewSession.Profile 'Pictures\ReClip') 'png'
                $autosaved = Assert-FixtureImage $original.FullName $Fixture 2
            } else {
                $clock = [Diagnostics.Stopwatch]::StartNew()
                $null = Wait-ForValue 'the two-second preview to expire' { !(Find-Control $previewApp $previewName) } 4
                $previewSeconds = $clock.Elapsed.TotalSeconds
                if ($previewSeconds -lt 1 -or $previewSeconds -gt 3.5) {
                    throw "Expected a two-second preview, measured $previewSeconds seconds."
                }
            }
            if (Find-Control $previewApp $editorName) { throw "The editor opened after $action." }
        } finally {
            Stop-TestProcess $previewSession.App
        }
    }

    $clipboardBefore = [RuneShot.Verification.Native]::GetClipboardSequenceNumber()
    Start-WindowCapture $Session $Fixture
    $null = Wait-Control $app $previewName
    if (Find-Control $app $editorName) { throw 'The preview opened an editor before it was clicked.' }
    $previewWindow = Assert-CapturePreviewDisplay $app $captureDisplay
    if ([RuneShot.Verification.Native]::Foreground() -eq [IntPtr]$previewWindow.Current.NativeWindowHandle) {
        throw 'Expected a visible screenshot preview without foreground activation.'
    }

    $clipboardPath = Join-Path $Session.Directory 'clipboard.png'
    $clipboardPng = Wait-ForValue 'a new PNG on the clipboard' {
        if ([RuneShot.Verification.Native]::GetClipboardSequenceNumber() -eq $clipboardBefore) { return }
        try { [Windows.Forms.Clipboard]::GetData('PNG') }
        catch [Runtime.InteropServices.ExternalException] {}
    } 4
    if ($clipboardPng -isnot [IO.MemoryStream]) { throw 'The clipboard PNG was not an image stream.' }
    try { [IO.File]::WriteAllBytes($clipboardPath, $clipboardPng.ToArray()) }
    finally { $clipboardPng.Dispose() }
    $clipboardImage = Assert-FixtureImage $clipboardPath $Fixture 2
    Click-Control $app (Wait-Control $app $previewName)
    $null = Wait-Control $app $editorName
    $null = Wait-ForValue 'the preview to close after opening the editor' { !(Find-Control $app $previewName) } 2
    $null = Wait-ForValue 'the screenshot editor to become foreground' {
        [RuneShot.Verification.Native]::Owner([RuneShot.Verification.Native]::Foreground()) -eq $app.Id
    } 3
    Press-Control $app 'Save image'
    $file = Wait-OutputFile (Join-Path $Session.Profile 'Pictures\ReClip') 'png'
    $savedImage = Assert-FixtureImage $file.FullName $Fixture 2
    if ($clipboardImage.width -ne $savedImage.width -or $clipboardImage.height -ne $savedImage.height) {
        throw 'The clipboard and editor received different screenshot dimensions.'
    }
    [pscustomobject]@{
        path = $savedImage.path; width = $savedImage.width; height = $savedImage.height
        clipboard = $clipboardImage.path; dismissible = $true; expires = $true; opensEditor = $true
        previewActivatesWindow = $false; autosaved = $autosaved.path
        previewOnCaptureDisplay = $captureDisplay; previewOnPrimaryDisplay = $primaryDisplay
        multipleDisplays = $multipleDisplays
        previewSeconds = $previewSeconds; noFeedback = $true; clipboardSwitch = $true
    }
}

function Test-Annotations {
    param($Session)
    $app = $Session.App
    $null = Wait-Control $app 'Captured screenshot pixels'
    function Click-EditorItem($control, [double]$from = 0.5, [double]$to = 0.5) {
        if (!$control.Current.IsEnabled -or $control.Current.ProcessId -ne $app.Id) { throw 'Expected an enabled test document control.' }
        $walker = [Windows.Automation.TreeWalker]::RawViewWalker
        $window = $control
        while ($window -and !$window.Current.NativeWindowHandle) { $window = $walker.GetParent($window) }
        if (!$window) { throw 'No HWND owns the annotation test control.' }
        # UI Automation exposes controls as soon as the inspector starts changing tools.
        # Wait for the final location before dispatching physical client coordinates.
        $bounds = Wait-ForValue 'settled editor control geometry' {
            $previous = $control.Current.BoundingRectangle
            Start-Sleep -Milliseconds 180
            $current = $control.Current.BoundingRectangle
            if (!$current.IsEmpty -and $current.Width -gt 0 -and $current.Height -gt 0 -and $current.Equals($previous)) {
                $current
            }
        }
        $y = [int]($bounds.Top + $bounds.Height / 2)
        $start = [RuneShot.Verification.Native+Point]::new([int]($bounds.Left + $bounds.Width * $from), $y)
        $end = [RuneShot.Verification.Native+Point]::new([int]($bounds.Left + $bounds.Width * $to), $y)
        [RuneShot.Verification.Native]::DragOwnedClient($app.Id, [IntPtr]$window.Current.NativeWindowHandle, $start, $end)
    }
    function Press-EditorItem([string]$name) {
        Click-EditorItem (Wait-Control $app $name)
    }
    Press-EditorItem 'Fit canvas'
    $directory = Join-Path $Session.Profile 'Pictures\ReClip'
    function Save-AnnotationSample([string]$stage) {
        $before = @{}
        Get-ChildItem -LiteralPath $directory -Filter '*.png' -ErrorAction SilentlyContinue | ForEach-Object {
            $before[$_.FullName] = $_.LastWriteTimeUtc
        }
        Press-EditorItem 'Save image'
        $file = Wait-ForValue "a saved $stage PNG" {
            Get-ChildItem -LiteralPath $directory -Filter '*.png' -ErrorAction SilentlyContinue |
                Where-Object { !$before.ContainsKey($_.FullName) -or $before[$_.FullName] -ne $_.LastWriteTimeUtc } |
                Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
        }
        $path = Join-Path $Session.Directory "$stage.png"
        Copy-Item -LiteralPath $file.FullName -Destination $path
        $bitmap = [Drawing.Bitmap]::new($path)
        try {
            if ($bitmap.Width -ne 960 -or $bitmap.Height -ne 540) {
                throw "Unexpected annotation output size $($bitmap.Width)x$($bitmap.Height)."
            }
            $rect = [Drawing.Rectangle]::new(0, 0, $bitmap.Width, $bitmap.Height)
            $bits = $bitmap.LockBits($rect, [Drawing.Imaging.ImageLockMode]::ReadOnly, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
            try {
                $rowSize = $bitmap.Width * 4
                $pixels = [byte[]]::new($rowSize * $bitmap.Height)
                for ($y = 0; $y -lt $bitmap.Height; $y++) {
                    [Runtime.InteropServices.Marshal]::Copy([IntPtr]::Add($bits.Scan0, $y * $bits.Stride), $pixels, $y * $rowSize, $rowSize)
                }
                return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($pixels))
            } finally { $bitmap.UnlockBits($bits) }
        } finally { $bitmap.Dispose() }
    }
    $original = Save-AnnotationSample 'background'
    $image = Wait-Control $app 'Captured screenshot pixels'
    # Draw immediately after opening the screenshot to verify the default tool.
    Click-EditorItem $image 0.30 0.70
    $drawn = Save-AnnotationSample 'drawn'
    if ($drawn -eq $original) { throw 'Pencil did not change any saved image pixels.' }
    $eraser = Find-Control $app 'Eraser' ([Windows.Automation.ControlType]::Button)
    if ($eraser) { Click-EditorItem $eraser } else {
        Press-EditorItem 'More tools'
        Press-EditorItem 'Eraser'
    }
    Click-EditorItem (Wait-Control $app 'Captured screenshot pixels')
    $partial = Save-AnnotationSample 'erased'
    if ($partial -eq $original -or $partial -eq $drawn) { throw 'Expected the brush to cut a portion of the Pencil stroke.' }
    $background = [Drawing.Bitmap]::new((Join-Path $Session.Directory 'background.png'))
    $beforeCut = [Drawing.Bitmap]::new((Join-Path $Session.Directory 'drawn.png'))
    $afterCut = [Drawing.Bitmap]::new((Join-Path $Session.Directory 'erased.png'))
    try {
        foreach ($fraction in 0.4, 0.5, 0.6) {
            $x = [int]($background.Width * $fraction)
            $marked = 0
            for ($y = 0; $y -lt $background.Height; $y++) {
                $sourceColor = $background.GetPixel($x, $y).ToArgb()
                $drawColor = $beforeCut.GetPixel($x, $y).ToArgb()
                if ($sourceColor -ne $drawColor) { $marked++ }
                $expected = if ($fraction -eq 0.5) { $sourceColor } else { $drawColor }
                if ($afterCut.GetPixel($x, $y).ToArgb() -ne $expected) { throw "Unexpected brush coverage at $x, $y." }
            }
            if (!$marked) { throw "The original stroke missed column $x." }
        }
    } finally { $background.Dispose(); $beforeCut.Dispose(); $afterCut.Dispose() }
    Press-EditorItem 'Undo'
    if ((Save-AnnotationSample 'undone') -ne $drawn) { throw 'Undo did not restore the Pencil mark.' }
    Press-EditorItem 'Redo'
    if ((Save-AnnotationSample 'redone') -ne $partial) { throw 'Redo did not restore the same brush cut.' }
    Press-EditorItem 'Undo'
    foreach ($format in 'PNG', 'JPEG', 'Cancel') {
        Press-EditorItem 'More tools'
        $menuFormat = if ($format -eq 'Cancel') { 'PNG' } else { $format }
        Press-EditorItem ("Export " + $menuFormat + [char]0x2026)
        $dialog = Wait-ForValue 'the owned Export image dialog' {
            Get-AppWindows $app | Where-Object { $_.Current.Name -eq 'Export image' } | Select-Object -First 1
        }
        $destination = if ($format -ne 'Cancel') { Join-Path $Session.Directory ("export." + $format.ToLowerInvariant()) }
        [RuneShot.Verification.Native]::ChooseExportDestination($app.Id, [IntPtr]$dialog.Current.NativeWindowHandle, $destination)
        if ($format -eq 'Cancel') {
            $null = Wait-Control $app 'Export cancelled'
            continue
        }
        $null = Wait-Control $app ("Exported " + $destination)
        $image = [Drawing.Bitmap]::new($destination)
        try {
            $expectedFormat = if ($format -eq 'PNG') { [Drawing.Imaging.ImageFormat]::Png } else { [Drawing.Imaging.ImageFormat]::Jpeg }
            if ($image.RawFormat.Guid -ne $expectedFormat.Guid -or $image.Width -ne 960 -or $image.Height -ne 540) {
                throw "Incorrect image dimensions or encoding for $format."
            }
        } finally { $image.Dispose() }
        if ($format -eq 'PNG' -and
            (Get-FileHash $destination).Hash -ne (Get-FileHash (Join-Path $Session.Directory 'drawn.png')).Hash) {
            throw 'The exported PNG differs from the saved Pencil revision.'
        }
    }
    Press-EditorItem 'Pen'
    Press-Control $app 'Add color' ([Windows.Automation.ControlType]::Button)
    $channel = Wait-Control $app 'Red channel' ([Windows.Automation.ControlType]::Slider)
    Click-EditorItem $channel 0.75 0.75
    Press-EditorItem 'Save color'
    $settingsFile = Join-Path $Session.Profile 'settings.json'
    $swatch = Wait-ForValue 'the custom picker color on disk' {
        if (Test-Path -LiteralPath $settingsFile) {
            (Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).editor.pen.palette |
                Where-Object { $_.name -like '#*' } | Select-Object -First 1
        }
    }
    $null = Wait-Control $app $swatch.name ([Windows.Automation.ControlType]::Button)
    $widthSlider = Wait-Control $app 'Stroke width (px)' ([Windows.Automation.ControlType]::Slider)
    Click-EditorItem $widthSlider 0.32 0.32
    $savedPen = Wait-ForValue 'the selected Pen color and width on disk' {
        if (Test-Path -LiteralPath $settingsFile) {
            $pen = (Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json).editor.pen
            if (($pen.color -join ',') -eq ($swatch.color -join ',') -and $pen.width -gt 8) { $pen }
        }
    }
    Stop-TestProcess $app -KeepHandle
    $restartDir = (New-Item -ItemType Directory -Path (Join-Path $Session.Directory 'restart')).FullName
    $restart = New-DesktopSession $Session.Executable $restartDir -AnnotationFixture -Profile $Session.Profile
    try {
        $app = $restart.App
        Confirm-TestOutputProfile $restart
        $null = Wait-Control $app $swatch.name ([Windows.Automation.ControlType]::Button)
        Press-EditorItem 'Fit canvas'
        Click-EditorItem (Wait-Control $app 'Captured screenshot pixels') 0.30 0.70
        $null = Save-AnnotationSample 'reopened'
        $bitmap = [Drawing.Bitmap]::new((Join-Path $Session.Directory 'reopened.png'))
        try {
            # Fully covered pixels in a straight section establish the applied color and width.
            $solid = 0
            for ($y = 0; $y -lt $bitmap.Height; $y++) {
                $pixel = $bitmap.GetPixel(480, $y)
                if ($pixel.R -eq $savedPen.color[0] -and $pixel.G -eq $savedPen.color[1] -and $pixel.B -eq $savedPen.color[2]) { $solid++ }
            }
            if ([Math]::Abs($solid - $savedPen.width) -gt 1) {
                throw "Expected the reopened Pen to draw $($savedPen.width) px of $($swatch.name), measured $solid solid pixels."
            }
        } finally { $bitmap.Dispose() }
    } finally { Stop-TestProcess $restart.App }
    [pscustomobject]@{
        sourcePixelHash = $original; pencilPixelHash = $drawn; draws = 1; erases = 1
        partialErase = $true; reopenedWidth = $savedPen.width; reopenedColor = $savedPen.color
        historyRoundTrip = $true; nativeExports = @('PNG', 'JPEG'); exportCancel = $true
    }
}

function Set-TestRecordingPreferences {
    param([Diagnostics.Process]$App, [switch]$Silent)
    Press-Control $App 'Settings' ([Windows.Automation.ControlType]::Button)
    Press-Control $App 'Video' ([Windows.Automation.ControlType]::TabItem)
    $preferences = [ordered]@{
        'Autosave original recordings' = [Windows.Automation.ToggleState]::On
        'Microphone by default' = [Windows.Automation.ToggleState]::Off
        'System sound by default' = [Windows.Automation.ToggleState]::Off
    }
    foreach ($name in $preferences.Keys) {
        Set-TestToggle $App $name $preferences[$name]
    }
    if ($Silent) {
        Press-Control $App 'Capture' ([Windows.Automation.ControlType]::TabItem)
        Set-CaptureFeedbackChoice $App 'settings-recording-none'
        Set-TestToggle $App 'Copy recordings to clipboard' Off
        Set-TestToggle $App 'Recording notification sound' Off
    }
    Press-Control $App 'Back'
}

function Get-FixtureMarkerX {
    param([string]$Path)
    $bitmap = [Drawing.Bitmap]::new($Path)
    try {
        # The fixture paints a 28-pixel gold marker below the middle of the window.
        $sumX = 0
        $markerSamples = 0
        for ($y = [int]($bitmap.Height * 0.60); $y -lt $bitmap.Height * 0.83; $y += 3) {
            for ($x = 0; $x -lt $bitmap.Width; $x += 3) {
                $pixel = $bitmap.GetPixel($x, $y)
                if ($pixel.R -gt 190 -and $pixel.G -gt 155 -and $pixel.B -lt 90) {
                    $sumX += $x
                    $markerSamples++
                }
            }
        }
        if ($markerSamples -lt 15) { throw "Could not locate the gold fixture marker in $Path." }
        [Math]::Round($sumX / $markerSamples, 1)
    } finally {
        $bitmap.Dispose()
    }
}

function Test-Recording {
    param($Session, $Fixture)
    $app = $Session.App
    Set-TestRecordingPreferences $app
    Start-WindowCapture $Session $Fixture -Video
    $null = Wait-Control $app 'Pause recording' -Seconds 30
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Add-Type -AssemblyName System.Windows.Forms
    $handleBounds = (Wait-Control $app 'Recording').Current.BoundingRectangle
    $start = [RuneShot.Verification.Native+Point]::new(
        [int]($handleBounds.Left + $handleBounds.Width / 2),
        [int]($handleBounds.Top + $handleBounds.Height / 2))
    $originDisplay = [Windows.Forms.Screen]::FromPoint([Drawing.Point]::new($start.X, $start.Y))
    $destination = [Windows.Forms.Screen]::AllScreens |
        Where-Object DeviceName -ne $originDisplay.DeviceName |
        Sort-Object { [Math]::Pow($_.Bounds.Left + $_.Bounds.Width / 2 - $start.X, 2) +
            [Math]::Pow($_.Bounds.Top + $_.Bounds.Height / 2 - $start.Y, 2) } |
        Select-Object -First 1
    if (!$destination) { $destination = $originDisplay }
    $area = $destination.WorkingArea
    $end = [RuneShot.Verification.Native+Point]::new(
        [int]($area.Left + $area.Width / 2), [int]($area.Top + $area.Height / 2))
    $crossesDisplays = $destination.DeviceName -ne $originDisplay.DeviceName
    $controller = [RuneShot.Verification.Native]::DragOwnedWindow($app.Id, $start, $end)
    $moved = Wait-ForValue 'the recording bar to move with its status handle' {
        $size = [RuneShot.Verification.Native]::Client($controller)
        $center = [RuneShot.Verification.Native]::Screen($controller, [RuneShot.Verification.Native+Point]::new(
            [int]($size.Width / 2), [int]($size.Height / 2)))
        if ($area.Contains($center.X, $center.Y) -and [Math]::Abs($center.X - $end.X) -lt $size.Width -and
            [Math]::Abs($center.Y - $end.Y) -lt 100 -and
            ($crossesDisplays -or [Math]::Abs($center.Y - $start.Y) -gt 75)) {
            [RuneShot.Verification.Native]::Screen($controller, [RuneShot.Verification.Native+Point]::new(0, 0))
        }
    } 3
    Start-Sleep -Milliseconds 750
    Press-Control $app 'Pause recording'
    $null = Wait-Control $app 'Resume recording'
    $pausedPosition = [RuneShot.Verification.Native]::Screen($controller, [RuneShot.Verification.Native+Point]::new(0, 0))
    if ($moved.X -ne $pausedPosition.X -or $moved.Y -ne $pausedPosition.Y) {
        throw 'Pausing reset the recording bar position.'
    }
    $pausedAt = $clock.Elapsed.TotalSeconds
    Start-Sleep -Milliseconds 1600
    $pausedFor = $clock.Elapsed.TotalSeconds - $pausedAt
    Press-Control $app 'Resume recording'
    $null = Wait-Control $app 'Pause recording'
    Start-Sleep -Milliseconds 750
    $clipboardBefore = [RuneShot.Verification.Native]::GetClipboardSequenceNumber()
    Press-Control $app 'Stop and save recording'
    $wall = $clock.Elapsed.TotalSeconds
    $file = Wait-OutputFile (Join-Path $Session.Profile 'Videos\ReClip') 'mp4'
    $preview = Wait-Control $app 'Open recording in ReClip'
    $null = Wait-Control $app 'First frame of recording' -Seconds 3
    $null = Assert-CapturePreviewDisplay $app $originDisplay.DeviceName
    if (Find-Control $app 'Playback position') { throw 'The recording editor opened before the preview was clicked.' }
    $clipboardFile = Wait-ForValue 'the new recording on the file clipboard' {
        if ([RuneShot.Verification.Native]::GetClipboardSequenceNumber() -eq $clipboardBefore) { return }
        try { [Windows.Forms.Clipboard]::GetFileDropList() | Select-Object -First 1 }
        catch [Runtime.InteropServices.ExternalException] {}
    } 3
    if ($clipboardFile -ne $file.FullName) { throw 'The clipboard did not point to the completed recording.' }
    Click-Control $app $preview
    $null = Wait-Control $app 'Playback position'
    $metadata = & ffprobe -v error -show_entries 'stream=codec_type,codec_name,width,height:format=duration' -of json $file.FullName
    if ($LASTEXITCODE -ne 0) { throw 'FFprobe could not open the published MP4.' }
    $metadata | Set-Content -LiteralPath (Join-Path $Session.Directory 'media.json') -Encoding UTF8
    $info = $metadata | ConvertFrom-Json
    $video = @($info.streams | Where-Object codec_type -eq 'video')
    $duration = [double]::Parse($info.format.duration, [Globalization.CultureInfo]::InvariantCulture)
    # Capture can begin shortly before the controller becomes visible. Keep that scheduling
    # allowance smaller than the deliberate paused interval.
    if ($video.Count -ne 1 -or $video[0].codec_name -ne 'h264' -or $duration -lt 1 -or
        $duration -gt ($wall - $pausedFor + 0.65)) {
        throw "Expected H.264 with the pause excluded. Media $duration s, elapsed $wall s, paused $pausedFor s."
    }
    $audio = @($info.streams | Where-Object codec_type -eq 'audio')
    $audioPeaks = @()
    for ($track = 0; $track -lt $audio.Count; $track++) {
        # A reserved AAC track lets users enable audio later in the same recording.
        $filter = 'astats=reset=0:measure_perchannel=none:measure_overall=Peak_level'
        $audioLog = & ffmpeg -hide_banner -nostats -i $file.FullName -map "0:a:$track" -af $filter -f null NUL 2>&1
        $decodeExit = $LASTEXITCODE
        $audioLog | Set-Content -LiteralPath (Join-Path $Session.Directory "audio-$track.log") -Encoding UTF8
        $peak = [regex]::Match(($audioLog -join "`n"), 'Peak level dB:\s*(\S+)')
        if ($decodeExit -ne 0 -or !$peak.Success -or $peak.Groups[1].Value -ne '-inf') {
            throw "Audio track $track was not silent with both inputs off. See audio-$track.log."
        }
        $audioPeaks += $peak.Groups[1].Value
    }
    $frame = Join-Path $Session.Directory 'recording-frame.png'
    & ffmpeg -v error -i $file.FullName -map '0:v:0' -frames:v 1 -update 1 $frame
    if ($LASTEXITCODE -ne 0) { throw 'FFmpeg could not decode the first recorded frame.' }
    $image = Assert-FixtureImage $frame $Fixture 12
    $laterFrame = Join-Path $Session.Directory 'recording-frame-later.png'
    & ffmpeg -v error -ss 0.55 -i $file.FullName -map '0:v:0' -frames:v 1 -update 1 $laterFrame
    if ($LASTEXITCODE -ne 0) { throw 'FFmpeg could not decode a later recorded frame.' }
    $markerStart = Get-FixtureMarkerX $frame
    $markerLater = Get-FixtureMarkerX $laterFrame
    if ([Math]::Abs($markerLater - $markerStart) -lt 8) {
        throw "Expected the fixture marker to move. Positions were $markerStart and $markerLater."
    }

    $directory = (New-Item -ItemType Directory -Path (Join-Path $Session.Directory 'silent')).FullName
    $silentSession = New-DesktopSession $Session.Executable $directory
    try {
        Confirm-TestOutputProfile $silentSession
        $silent = $silentSession.App
        Set-TestRecordingPreferences $silent -Silent
        Start-WindowCapture $silentSession $Fixture -Video
        $null = Wait-Control $silent 'Pause recording' -Seconds 30
        Start-Sleep -Milliseconds 650
        $sequence = [RuneShot.Verification.Native]::GetClipboardSequenceNumber()
        Press-Control $silent 'Stop and save recording'
        $null = Wait-OutputFile (Join-Path $silentSession.Profile 'Videos\ReClip') 'mp4'
        $null = Wait-ForValue 'the finished recording controls to close' {
            !(Find-Control $silent 'Recording controls')
        } 4
        if ((Find-Control $silent 'Open recording in ReClip') -or (Find-Control $silent 'Playback position')) {
            throw 'A recording window appeared in No feedback mode.'
        }
        if ([RuneShot.Verification.Native]::GetClipboardSequenceNumber() -ne $sequence) {
            throw 'The clipboard changed with recording clipboard copy switched off.'
        }
    } finally { Stop-TestProcess $silentSession.App }

    [pscustomobject]@{
        path = $file.FullName
        durationSeconds = $duration
        elapsedSeconds = [Math]::Round($wall, 2)
        pausedSeconds = [Math]::Round($pausedFor, 2)
        codec = $video[0].codec_name
        audioPeakDb = $audioPeaks
        markerX = @($markerStart, $markerLater)
        width = $image.width
        height = $image.height
        controllerDisplayBefore = $originDisplay.DeviceName
        controllerDisplayAfter = $destination.DeviceName
        previewOnCaptureDisplay = $originDisplay.DeviceName
        clipboard = $clipboardFile
        firstFramePreview = $true
        noFeedback = $true
        clipboardSwitch = $true
        controllerPosition = @($moved.X, $moved.Y)
    }
}
