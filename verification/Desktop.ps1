Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
if (!('RuneShot.Verification.Native' -as [type])) {
    Add-Type -Path @((Join-Path $PSScriptRoot 'Native.cs'), (Join-Path $PSScriptRoot 'CursorProbe.cs'))
}

function Wait-ForValue {
    param([string]$Description, [scriptblock]$Probe, [int]$Seconds = 10)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $value = & $Probe
        if ($value) { return $value }
        Start-Sleep -Milliseconds 75
    } while ($clock.Elapsed.TotalSeconds -lt $Seconds)
    throw "Timed out waiting for $Description."
}

function Get-AppWindows {
    param([Diagnostics.Process]$Process)
    if ($Process.HasExited) { throw "Test process $($Process.Id) exited with code $($Process.ExitCode)." }
    foreach ($handle in [RuneShot.Verification.Native]::Windows($Process.Id)) {
        try {
            $client = [RuneShot.Verification.Native]::Client($handle)
            if ($client.Width -lt 32 -or $client.Height -lt 32) { continue }
            $window = [Windows.Automation.AutomationElement]::FromHandle($handle)
            if ($window) { $window }
        } catch [ComponentModel.Win32Exception] {
            if ($_.Exception.NativeErrorCode -ne 1400) { throw }
        } catch [Windows.Automation.ElementNotAvailableException] {
            # Rune may close one of its windows while opening the next.
        }
    }
}

function Find-Control {
    param([Diagnostics.Process]$Process, [string[]]$Names, [Windows.Automation.ControlType]$Type)
    $element = [Windows.Automation.AutomationElement]
    $scope = [Windows.Automation.TreeScope]::Descendants
    foreach ($window in (Get-AppWindows $Process)) {
        foreach ($name in $Names) {
            $condition = [Windows.Automation.PropertyCondition]::new($element::NameProperty, $name)
            if ($Type) {
                $role = [Windows.Automation.PropertyCondition]::new($element::ControlTypeProperty, $Type)
                $condition = [Windows.Automation.AndCondition]::new($condition, $role)
            }
            try {
                $match = $window.FindFirst($scope, $condition)
                if ($match) { return $match }
            } catch [Windows.Automation.ElementNotAvailableException] {
                # Opening a selector can destroy a window during enumeration.
            }
        }
    }
}

function Wait-Control {
    param([Diagnostics.Process]$Process, [string[]]$Names, [Windows.Automation.ControlType]$Type, [int]$Seconds = 12)
    Wait-ForValue ($Names -join ' / ') { Find-Control $Process $Names $Type } $Seconds
}

function Invoke-Control {
    param([Diagnostics.Process]$Process, [Windows.Automation.AutomationElement]$Control)
    if ($Control.Current.ProcessId -ne $Process.Id -or !$Control.Current.IsEnabled) {
        throw "Control '$($Control.Current.Name)' is disabled or belongs to another process."
    }
    $pattern = $null
    if ($Control.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
        $pattern.Invoke()
    } elseif ($Control.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
        $pattern.Select()
    } else {
        Click-Control $Process $Control
    }
}

function Click-Control {
    param([Diagnostics.Process]$Process, [Windows.Automation.AutomationElement]$Control)
    $bounds = $Control.Current.BoundingRectangle
    if ($Control.Current.ProcessId -ne $Process.Id -or !$Control.Current.IsEnabled -or
        $bounds.IsEmpty -or $bounds.Width -lt 1 -or $bounds.Height -lt 1) {
        throw "Control '$($Control.Current.Name)' has no safe hit rectangle."
    }
    $point = [RuneShot.Verification.Native+Point]::new(
        [int]($bounds.Left + $bounds.Width / 2), [int]($bounds.Top + $bounds.Height / 2))
    [RuneShot.Verification.Native]::Click($Process.Id, $point)
}

function Press-Control {
    param([Diagnostics.Process]$Process, [string[]]$Names, [Windows.Automation.ControlType]$Type)
    Invoke-Control $Process (Wait-Control $Process $Names $Type)
}

function Write-WindowTree {
    param([Diagnostics.Process]$Process, [string]$Path)
    $entries = foreach ($window in (Get-AppWindows $Process)) {
        $elements = $window.FindAll([Windows.Automation.TreeScope]::Descendants,
            [Windows.Automation.Condition]::TrueCondition)
        foreach ($element in (@($window) + @($elements | Select-Object -First 350))) {
            try {
                [pscustomobject]@{
                    name = $element.Current.Name
                    role = $element.Current.ControlType.ProgrammaticName
                    id = $element.Current.AutomationId
                    enabled = $element.Current.IsEnabled
                    bounds = $element.Current.BoundingRectangle.ToString()
                }
            } catch [Windows.Automation.ElementNotAvailableException] {}
        }
    }
    ConvertTo-Json -InputObject @($entries) -Depth 4 | Set-Content -LiteralPath $Path -Encoding UTF8
}

function Start-TestProcess {
    param([string]$Executable, [string[]]$Arguments, [string]$Log, [hashtable]$Environment = @{})
    $options = @{
        FilePath = $Executable
        ArgumentList = $Arguments
        RedirectStandardError = $Log
        RedirectStandardOutput = "$Log.stdout"
        Environment = $Environment
        PassThru = $true
    }
    Start-Process @options
}

function Stop-TestProcess {
    param([Diagnostics.Process]$Process, [switch]$KeepHandle)
    if ($Process -and !$Process.HasExited) {
        $null = $Process.CloseMainWindow()
        if (!$Process.WaitForExit(2500)) {
            $Process.Kill()
            $null = $Process.WaitForExit(2500)
        }
    }
    if ($Process -and !$KeepHandle) { $Process.Dispose() }
}

function New-DesktopSession {
    param([string]$Executable, [string]$Directory, [switch]$Editor, [switch]$AnnotationFixture, [string]$Profile, [switch]$StressCanvas, [switch]$TrayLauncher)
    if (!$Profile) { $Profile = Join-Path $Directory 'profile' }
    New-Item -ItemType Directory -Force $profile | Out-Null
    $flags = @('--theme', 'light', '--size', '1152x860', '--verification-session', '--verification-keep-running')
    if ($TrayLauncher) { $flags = @('--theme', 'light', '--verification-session') }
    if ($Editor) { $flags += @('--scene', 'editor-light') }
    if ($AnnotationFixture) { $flags += '--verification-annotation-fixture' }
    $app = Start-TestProcess $Executable $flags (Join-Path $Directory 'app.log') @{
        RUNESHOT_VERIFICATION_PROFILE = $profile
        RUNESHOT_VERIFICATION_STRESS_CANVAS = $(if ($StressCanvas) { '1' } else { $null })
        RUNESHOT_VERIFICATION_TRAY_LAUNCHER = $(if ($TrayLauncher) { '1' } else { $null })
        RUNE_FRAME_LOG = Join-Path $Directory 'frames.jsonl'
        RUNE_WIN32_DISABLE_STAGED_RESIZE = $null
    }
    [pscustomobject]@{ App = $app; Profile = $profile; Directory = $Directory; Executable = $Executable }
}

function Confirm-TestOutputProfile {
    param($Session)
    $marker = Join-Path $Session.Profile ("rune-shot-verification-" + $Session.App.Id + ".ready")
    $null = Wait-ForValue 'the release to confirm its test output directory (build it from this checkout)' {
        if ($Session.App.HasExited) { throw "ReClip exited while initializing the test profile. See app.log." }
        (Test-Path -LiteralPath $marker) -and (([string](Get-Content -LiteralPath $marker -Raw)).Trim() -eq '1')
    } 6
}

function New-CaptureFixture {
    param([string]$Directory, [switch]$Animate, [switch]$SecondaryDisplay)
    $title = 'ReClip QA ' + [Guid]::NewGuid().ToString('N').Substring(0, 12)
    $script = Join-Path $PSScriptRoot 'Fixture.ps1'
    $flags = @('-NoProfile', '-STA', '-File', ('"{0}"' -f $script), '-Title', ('"{0}"' -f $title))
    if ($Animate) { $flags += '-Animate' }
    if ($SecondaryDisplay) { $flags += '-SecondaryDisplay' }
    $app = Start-TestProcess (Get-Command powershell.exe -ErrorAction Stop).Source $flags (Join-Path $Directory 'fixture.log')
    try {
        $window = Wait-ForValue 'the owned capture fixture' {
            Get-AppWindows $app | Where-Object { $_.Current.Name -eq $title } | Select-Object -First 1
        }
        [pscustomobject]@{ Process = $app; Title = $title; Hwnd = [IntPtr]$window.Current.NativeWindowHandle }
    } catch {
        Stop-TestProcess $app
        throw
    }
}

function Save-DesktopEvidence {
    param([IntPtr]$Window, [string]$Path)
    $size = [RuneShot.Verification.Native]::Client($Window)
    $origin = [RuneShot.Verification.Native]::Screen($Window, [RuneShot.Verification.Native+Point]::new(0, 0))
    if ([RuneShot.Verification.Native]::Foreground() -ne $Window) { throw 'Window lost focus before evidence capture.' }
    $bitmap = [Drawing.Bitmap]::new($size.Width, $size.Height)
    try {
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.CopyFromScreen($origin.X, $origin.Y, 0, 0, $bitmap.Size)
            $bitmap.Save($Path, [Drawing.Imaging.ImageFormat]::Png)
        } finally {
            $graphics.Dispose()
        }
    } finally {
        $bitmap.Dispose()
    }
}
