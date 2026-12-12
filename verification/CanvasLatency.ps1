# The input producer posts only to the fixture HWND. QPC ranges select frames from Rune's log.
function Test-CanvasLatency($Session) {
    $app = $Session.App
    $image = Wait-Control $app 'Captured screenshot pixels'
    $window = $image
    while ($window -and !$window.Current.NativeWindowHandle) {
        $window = [Windows.Automation.TreeWalker]::RawViewWalker.GetParent($window)
    }
    if (!$window -or $window.Current.ProcessId -ne $app.Id) { throw 'Could not find the owned editor window.' }
    $handle = [IntPtr]$window.Current.NativeWindowHandle
    function Get-Point($control, [double]$x = 0.5, [double]$y = 0.5) {
        $rect = $control.Current.BoundingRectangle
        [RuneShot.Verification.Native+Point]::new([int]($rect.Left + $rect.Width * $x), [int]($rect.Top + $rect.Height * $y))
    }
    function Click-At($point) {
        $null = [RuneShot.Verification.Native]::ClickOwnedButton($app.Id, $handle, $point)
    }
    function Choose($name) {
        $control = Wait-Control $app $name ([Windows.Automation.ControlType]::Button)
        Click-At (Get-Point $control)
        Start-Sleep -Milliseconds 230
    }
    function Percentile95($samples) {
        if (!$samples.Count) { return $null }
        $sorted = @($samples | Sort-Object)
        [Math]::Round($sorted[[int][Math]::Ceiling(0.95 * $sorted.Count) - 1], 2)
    }
    Choose 'Fit canvas'
    $image = Wait-Control $app 'Captured screenshot pixels'
    $from = Get-Point $image 0.2
    $to = Get-Point $image 0.8
    Click-At (Get-Point $image 0.1 0.25)
    # Warm the document renderer and wait for startup windows to finish initializing their trace.
    Start-Sleep -Milliseconds 1800
    $ranges = @()
    foreach ($action in 'Pen', 'Eraser hover', 'Brush erase') {
        if ($action -eq 'Pen') { Choose 'Pen' }
        if ($action -eq 'Eraser hover') {
            $eraser = Find-Control $app 'Eraser' ([Windows.Automation.ControlType]::Button)
            if (!$eraser) { Choose 'More tools' }
            Choose 'Eraser'
            $null = Wait-Control $app 'Eraser diameter' ([Windows.Automation.ControlType]::Slider)
        }
        $start = [RuneShot.Verification.Native]::ClockNanoseconds()
        [RuneShot.Verification.Native]::SweepOwnedCanvas($app.Id, $handle, $from, $to, $action -ne 'Eraser hover')
        $end = [RuneShot.Verification.Native]::ClockNanoseconds()
        $ranges += [pscustomobject]@{ action = $action; start = $start; end = $end }
        Start-Sleep -Milliseconds 250
    }
    $ranges | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Session.Directory 'input-ranges.json')

    # A separately drawn mark gives Undo and Redo a known screen pixel to restore.
    Choose 'Pen'
    $width = Wait-Control $app 'Stroke width (px)' ([Windows.Automation.ControlType]::Slider)
    Click-At (Get-Point $width 0.36)
    Start-Sleep -Milliseconds 180
    $image = Wait-Control $app 'Captured screenshot pixels'
    $left = Get-Point $image 0.3 0.68
    $right = Get-Point $image 0.7 0.68
    $point = Get-Point $image 0.5 0.68
    $undoTimings = @()
    $redoTimings = @()
    $readTimings = @()
    $historyRanges = @()
    $reader = [RuneShot.Verification.Native+CanvasCompositionSample]::new($app.Id, $handle, $point)
    function Observe-History($action, $color, $delay, $iteration) {
        try {
            $button = Wait-Control $app $action ([Windows.Automation.ControlType]::Button)
            if (!$button.Current.IsEnabled -or $button.Current.ProcessId -ne $app.Id) {
                throw "The owned $action command must be enabled before pressing it."
            }
            $reader.ClickUntil((Get-Point $button), $color, $delay)
        }
        catch {
            $reason = $_.Exception.GetBaseException().Message
            try {
                function Save-ObservedBitmap($name) {
                    $bitmap = [Drawing.Bitmap]::FromHbitmap($reader.CapturedBitmap)
                    try { $bitmap.Save((Join-Path $Session.Directory "$name.png"), [Drawing.Imaging.ImageFormat]::Png) }
                    finally { $bitmap.Dispose() }
                }
                Save-ObservedBitmap 'history-timeout'
                Start-Sleep -Milliseconds 350
                $later = $reader.Read()
                Save-ObservedBitmap 'history-later'
                Write-WindowTree $app (Join-Path $Session.Directory 'history-timeout-uia.json')
                $imageBounds = (Wait-Control $app 'Captured screenshot pixels').Current.BoundingRectangle
                $priorAction = if ($action -eq 'Undo') { 'Redo complete' } else { 'Undo complete' }
                $previousStillShown = $null -ne (Find-Control $app $priorAction)
                $save = Get-Point (Wait-Control $app 'Save image')
                Click-At $save
                $file = Wait-ForValue 'the isolated document after a history timeout' {
                    Get-ChildItem -LiteralPath (Join-Path $Session.Profile 'Pictures\ReClip') -Filter '*.png' -ErrorAction SilentlyContinue |
                        Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
                } 5
                Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $Session.Directory 'history-reference.png')
                $reason += (' After 350 ms: COLORREF {0:X6}; image bounds {1}.' -f $later, $imageBounds)
                if ($previousStillShown) {
                    # Diagnostic only, after conserving the original evidence. A successful
                    # accessibility action never turns a missed pointer activation into a pass.
                    $control = Find-Control $app $action ([Windows.Automation.ControlType]::Button)
                    $pattern = $null
                    if ($control -and $control.Current.IsEnabled -and $control.Current.ProcessId -eq $app.Id -and
                        $control.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
                        $pattern.Invoke()
                        Start-Sleep -Milliseconds 400
                        $afterInvoke = $reader.Read()
                        [pscustomobject]@{ action = $action; expectedPixel = $color; observedPixel = $afterInvoke } |
                            ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Session.Directory 'uia-invoke-diagnostic.json')
                        $reason += (' Separate UIA Invoke observed COLORREF {0:X6}.' -f $afterInvoke)
                    }
                }
            } catch { $reason += " Evidence capture: $($_.Exception.Message)" }
            throw "$action at iteration $iteration (deferred read $delay ms) failed. $reason"
        }
    }
    try {
        $background = $reader.Read()
        [RuneShot.Verification.Native]::DragOwnedClient($app.Id, $handle, $left, $right)
        Start-Sleep -Milliseconds 350
        $drawn = $reader.Read()
        $readable = $background -eq 0xFAF6F4 -and $drawn -eq 0xFFA84F
        if (!$readable) {
            throw ('Cannot measure history latency. Expected fixture and ink COLORREFs FAF6F4/FFA84F, sampled {0:X6}/{1:X6}.' -f $background, $drawn)
        }
        # Redo becomes enabled after Undo. Warm both code paths before sampling.
        $null = Observe-History 'Undo' $background 0 'warm-up'
        $null = Observe-History 'Redo' $drawn 0 'warm-up'
        foreach ($i in 1..20) {
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $null = $reader.Read()
            $readTimings += $clock.Elapsed.TotalMilliseconds
            $undoTimings += (Observe-History 'Undo' $background 0 $i).Milliseconds
            $redoTimings += (Observe-History 'Redo' $drawn 0 $i).Milliseconds
        }
        # PrintWindow is synchronous. Give the editor time to submit its input frame
        # before sampling the composed pixel in this independent set of observations.
        foreach ($i in 1..20) {
            $historyRanges += [pscustomobject]@{ action = 'Undo'; observation = Observe-History 'Undo' $background 150 $i }
            $historyRanges += [pscustomobject]@{ action = 'Redo'; observation = Observe-History 'Redo' $drawn 150 $i }
        }
    } finally { $reader.Dispose() }
    $frames = @(Get-Content (Join-Path $Session.Directory 'frames.jsonl') | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.PSObject.Properties['total'] })
    $historyFrames = @(foreach ($range in $historyRanges) {
        $observation = $range.observation
        $frame = $frames | Where-Object {
            $_.inputs -gt 0 -and $_.t -ge $observation.PostedNs -and $_.t -le $observation.ObservedNs
        } | Select-Object -First 1
        if (!$frame) { throw "No input-bearing frame matched $($range.action) at $($observation.PostedNs)." }
        # Rune logs entry in t and elapsed entry-to-present in total. Its present phase
        # starts immediately after GPU submit. The confirmed pixel may arrive in a later frame.
        $submitted = $frame.t + $frame.total - $frame.present
        [pscustomobject]@{
            action = $range.action; releaseNs = $observation.PostedNs; observedPixelNs = $observation.ObservedNs
            frameStartedNs = $frame.t; frameSubmittedNs = $submitted; inputs = $frame.inputs
            clickToFirstInputSubmitMs = ($submitted - $observation.PostedNs) / 1e6
        }
    })
    ConvertTo-Json -InputObject $historyFrames | Set-Content -LiteralPath (Join-Path $Session.Directory 'history-frames.json')
    $phases = foreach ($range in $ranges) {
        $active = @($frames | Where-Object { $_.t -ge $range.start -and $_.t -le $range.end -and $_.inputs -gt 0 })
        if ($active.Count -lt 5) { throw "Insufficient frame samples for $($range.action)." }
        $intervals = @(for ($i = 1; $i -lt $active.Count; $i++) { ($active[$i].t - $active[$i-1].t) / 1e6 })
        [pscustomobject]@{
            action = $range.action; frames = $active.Count
            frameP95Ms = Percentile95 @($active | ForEach-Object { $_.total / 1e6 })
            buildP95Ms = Percentile95 @($active | ForEach-Object { $_.build / 1e6 })
            intervalP95Ms = Percentile95 $intervals
        }
    }
    [pscustomobject]@{
        phases = @($phases); sourcePixel = $background; drawnPixel = $drawn
        windowReadbackAvailable = $readable; compositionReadP95Ms = Percentile95 $readTimings
        historySamplesPerAction = $undoTimings.Count; holdMs = 28; historyTimingStartsAt = 'button release'
        undoToFirstInputSubmitP95Ms = Percentile95 @($historyFrames | Where-Object action -eq 'Undo' | ForEach-Object clickToFirstInputSubmitMs)
        redoToFirstInputSubmitP95Ms = Percentile95 @($historyFrames | Where-Object action -eq 'Redo' | ForEach-Object clickToFirstInputSubmitMs)
        undoToPixelP95Ms = Percentile95 $undoTimings; redoToPixelP95Ms = Percentile95 $redoTimings
    }
}
