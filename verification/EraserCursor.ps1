# Inspect the actual OS cursor only while the physical pointer belongs to the foreground fixture.
function Test-EraserCursor($Session) {
    $app = $Session.App
    $image = Wait-Control $app 'Captured screenshot pixels'
    $window = $image
    while ($window -and !$window.Current.NativeWindowHandle) {
        $window = [Windows.Automation.TreeWalker]::RawViewWalker.GetParent($window)
    }
    if (!$window -or $window.Current.ProcessId -ne $app.Id) { throw 'Missing owned editor HWND.' }
    $handle = [IntPtr]$window.Current.NativeWindowHandle
    function PointOn($control, [double]$fraction = 0.5) {
        $rect = $control.Current.BoundingRectangle
        [RuneShot.Verification.Native+Point]::new(($rect.Left + $rect.Width * $fraction), ($rect.Top + $rect.Height / 2))
    }
    function PressOwned($control) {
        $point = PointOn $control
        [RuneShot.Verification.Native]::DragOwnedClient($app.Id, $handle, $point, $point)
        Start-Sleep -Milliseconds 180
    }
    function ConfirmRing($sample, [bool]$controlHeld) {
        if ($sample.Width -ne $sample.Height -or $sample.Width -lt 6 -or
            [math]::Abs($sample.HotspotX - $sample.Width / 2) -gt 1 -or
            [math]::Abs($sample.HotspotY - $sample.Height / 2) -gt 1 -or $sample.CenterAlpha -gt 32) {
            throw "Unexpected native ring extent/hotspot/center: $($sample | ConvertTo-Json -Compress)"
        }
        if ($controlHeld) {
            if ($sample.RedPixels -lt 4) { throw 'The Ctrl cursor did not contain the red eraser ring.' }
        } elseif ($sample.WhitePixels -lt 4 -or $sample.RedPixels -gt 0) {
            throw 'The brush cursor did not contain the neutral eraser ring.'
        }
    }

    $point = PointOn $image
    $unavailable = $null
    $probe = [RuneShot.Verification.Native+OwnedCursorProbe]::TryStart($app.Id, $handle, $point, [ref]$unavailable)
    if (!$probe) {
        return [pscustomobject]@{ blocked = $unavailable }
    }
    $target = $null
    try {
        $background = $probe.ScreenPixel()
        [RuneShot.Verification.Native]::DragOwnedClient($app.Id, $handle, (PointOn $image 0.30), (PointOn $image 0.70))
        Start-Sleep -Milliseconds 350
        $drawn = $probe.ScreenPixel()
        $eraser = Find-Control $app 'Eraser' ([Windows.Automation.ControlType]::Button)
        if (!$eraser) {
            PressOwned (Wait-Control $app 'More tools')
            $eraser = Wait-Control $app 'Eraser'
        }
        PressOwned $eraser
        # Posted toolbar clicks stay in the fixture. Send a local move back to the
        # physically guarded canvas point so Rune resolves its cursor for that point.
        $probe.RefreshHover()
        Start-Sleep -Milliseconds 240
        $normal = $probe.Read()
        ConfirmRing $normal $false
        # Check the target independently of the cursor by sampling the same stroke away
        # from the physical pointer, where the red cursor bitmap cannot cover the ink.
        $target = [RuneShot.Verification.Native+CanvasCompositionSample]::new($app.Id, $handle, (PointOn $image 0.4))
        $originalInk = $target.Read()
        if ($originalInk -ne 0xFFA84F) { throw ('Expected blue test stroke, saw COLORREF {0:X6}.' -f $originalInk) }
        $probe.HoldControl()
        Start-Sleep -Milliseconds 240
        $control = $probe.Read()
        ConfirmRing $control $true
        $highlight = $target.Read()
        $red = $highlight -band 255
        $blue = ($highlight -shr 16) -band 255
        if ($red -le $blue + 40) { throw ('Expected red target feedback, saw COLORREF {0:X6}.' -f $highlight) }
        $probe.ReleaseControl()
        Start-Sleep -Milliseconds 240
        $restored = $probe.Read()
        ConfirmRing $restored $false
        if ($target.Read() -ne $originalInk) { throw 'Releasing Ctrl did not restore the blue stroke.' }
        [pscustomobject]@{
            blocked = $null; normal = $normal; control = $control; restored = $restored
            targetBefore = $originalInk; targetDuringCtrl = $highlight
            screenSourcePixel = $background; screenInkPixel = $drawn
            desktopInkVisible = ($background -eq 0xFAF6F4 -and $drawn -eq 0xFFA84F)
        }
    } finally {
        if ($target) { $target.Dispose() }
        $probe.Dispose()
    }
}
