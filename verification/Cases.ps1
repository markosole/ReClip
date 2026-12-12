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
    Start-WindowCapture $Session $Fixture
    $null = Wait-Control $app 'Fit' ([Windows.Automation.ControlType]::Text)
    Press-Control $app 'Zoom in'
    $null = Wait-ForValue 'zoom to leave Fit' {
        !(Find-Control $app 'Fit' ([Windows.Automation.ControlType]::Text))
    }
    Press-Control $app 'Fit canvas'
    $null = Wait-Control $app 'Fit' ([Windows.Automation.ControlType]::Text)
    Press-Control $app 'Layers'
    $null = Wait-Control $app 'Layers inspector'
    Write-WindowTree $app (Join-Path $Session.Directory 'editor-uia.json')
    [pscustomobject]@{ zoomIn = $true; fit = $true; layers = $true }
}

function Start-WindowCapture {
    param($Session, $Fixture, [switch]$Video)
    $app = $Session.App
    $button = Wait-Control $app 'Window' ([Windows.Automation.ControlType]::RadioButton)
    $launcher = Get-AppWindows $app | Where-Object { $_.Current.NativeWindowHandle } | Select-Object -First 1
    [RuneShot.Verification.Native]::Focus([IntPtr]$launcher.Current.NativeWindowHandle)
    Click-Control $app $button
    $null = Wait-ForValue 'Window capture mode to be selected' {
        $choice = Find-Control $app 'Window' ([Windows.Automation.ControlType]::RadioButton)
        $selection = $null
        $choice -and $choice.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$selection) -and
            $selection.Current.IsSelected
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

function Test-Screenshot {
    param($Session, $Fixture)
    Start-WindowCapture $Session $Fixture
    Press-Control $Session.App 'Save image'
    $file = Wait-OutputFile (Join-Path $Session.Profile 'Pictures\ReClip') 'png'
    Assert-FixtureImage $file.FullName $Fixture 2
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
    param([Diagnostics.Process]$App)
    Press-Control $App 'Settings' ([Windows.Automation.ControlType]::Button)
    Press-Control $App 'Video' ([Windows.Automation.ControlType]::TabItem)
    $preferences = [ordered]@{
        'Autosave original recordings' = [Windows.Automation.ToggleState]::On
        'Microphone by default' = [Windows.Automation.ToggleState]::Off
        'System sound by default' = [Windows.Automation.ToggleState]::Off
    }
    foreach ($name in $preferences.Keys) {
        $expected = $preferences[$name]
        $toggle = Wait-Control $App $name ([Windows.Automation.ControlType]::CheckBox)
        $pattern = $toggle.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
        if ($pattern.Current.ToggleState -ne $expected) { $pattern.Toggle() }
        $null = Wait-ForValue "$name to be $expected" {
            $current = Find-Control $App $name ([Windows.Automation.ControlType]::CheckBox)
            $current -and $current.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq $expected
        }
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
    Start-Sleep -Milliseconds 750
    Press-Control $app 'Pause recording'
    $null = Wait-Control $app 'Resume recording'
    $pausedAt = $clock.Elapsed.TotalSeconds
    Start-Sleep -Milliseconds 1600
    $pausedFor = $clock.Elapsed.TotalSeconds - $pausedAt
    Press-Control $app 'Resume recording'
    $null = Wait-Control $app 'Pause recording'
    Start-Sleep -Milliseconds 750
    Press-Control $app 'Stop and save recording'
    $wall = $clock.Elapsed.TotalSeconds
    $file = Wait-OutputFile (Join-Path $Session.Profile 'Videos\ReClip') 'mp4'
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
    }
}
