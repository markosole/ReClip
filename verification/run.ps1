#requires -Version 7.4
param(
    [string]$Tests = 'all',
    [switch]$List,
    [string]$Executable,
    [string]$OutputDirectory,
    [ValidateRange(50, 500)][int]$HoverBudgetMs = 125,
    [ValidateRange(50, 1000)][int]$BlackBandBudgetMs = 150
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2.0

$catalog = [ordered]@{
    workspace = 'Run the locked Rust workspace and all-target tests.'
    launchersettings = 'Open the tray Capture launcher and verify window sizes, focus, and reopening Settings.'
    resize = 'Drag the native editor in both axes and sample its moving and settled client edge.'
    hover = 'Measure three consecutive visible button highlights before and after repeated drags.'
    screenshot = 'Capture an owned window, verify its clipboard image, and exercise the screenshot preview.'
    recording = 'Record an owned animated window, drag the controls, pause, resume, stop, and verify the silent MP4.'
    editor = 'Open a screenshot directly in the editor and operate Zoom in, Fit, and Layers.'
    annotations = 'Draw, erase, undo and redo a Pencil mark in a generated editor fixture, compare saved pixels, and export PNG and JPEG through the native file picker.'
    canvaslatency = 'Replay 120 Hz input in the native editor and measure frames and visible undo/redo where window readback is available.'
    canvaslatency4k = 'Run the native canvas latency case on a 3840x2160 image with 500 editable strokes.'
    erasercursor = 'Inspect the native white and Ctrl-red eraser cursor bitmaps in the foreground test editor.'
}

if ($List) {
    foreach ($name in $catalog.Keys) { '{0,-12} {1}' -f $name, $catalog[$name] }
    'all          Run every case above in that order.'
    return
}

$selection = @($Tests.Split(',') | ForEach-Object { $_.Trim().ToLowerInvariant() } | Select-Object -Unique)
if ($selection.Count -eq 1 -and $selection[0] -eq 'all') { $selection = @($catalog.Keys) }
foreach ($name in $selection) {
    if (!$catalog.Contains($name)) { throw "Unknown test '$name'. Use -List." }
}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'This verification runner requires Windows.' }

$desktop = @($selection | Where-Object { $_ -ne 'workspace' })

$appDirectory = Split-Path $PSScriptRoot -Parent
if (!$OutputDirectory) { $OutputDirectory = Join-Path $appDirectory 'artifacts\verification' }
$baseOutput = (New-Item -ItemType Directory -Force $OutputDirectory).FullName
$key = (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$runDirectory = (New-Item -ItemType Directory -Path (Join-Path $baseOutput $key)).FullName
$results = [Collections.Generic.List[object]]::new()
$release = $null
$checksum = $null

function Invoke-Cargo {
    param([string[]]$Arguments, [string]$Directory)
    $options = @{
        FilePath = (Get-Command cargo.exe -ErrorAction Stop).Source
        ArgumentList = $Arguments
        WorkingDirectory = $appDirectory
        RedirectStandardOutput = Join-Path $Directory 'cargo.stdout.log'
        RedirectStandardError = Join-Path $Directory 'cargo.stderr.log'
        WindowStyle = 'Hidden'
        PassThru = $true
        Wait = $true
    }
    $process = Start-Process @options
    try {
        if ($process.ExitCode -ne 0) {
            throw "Cargo exited with $($process.ExitCode). See $($options.RedirectStandardError) and cargo.stdout.log."
        }
    } finally {
        $process.Dispose()
    }
}

function Invoke-DesktopCase {
    param([string]$Name, [string]$Directory)
    $session = $null
    $fixture = $null
    $desktopMutex = [Threading.Mutex]::new($false, 'Local\RuneShot.Verification.Desktop')
    $locked = $false
    try {
        try { $locked = $desktopMutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $locked = $true }
        if (!$locked) { throw 'A separate ReClip verification case is using this desktop.' }
        $showEditor = $Name -in @('resize', 'hover')
        $usesDocumentFixture = $Name -in @('annotations', 'canvaslatency', 'canvaslatency4k', 'erasercursor')
        $session = New-DesktopSession $release $Directory -Editor:$showEditor -AnnotationFixture:$usesDocumentFixture -StressCanvas:($Name -eq 'canvaslatency4k') -TrayLauncher:($Name -eq 'launchersettings')
        if ($usesDocumentFixture -or $Name -in @('screenshot', 'recording', 'launchersettings')) { Confirm-TestOutputProfile $session }
        if (!$showEditor -and !$usesDocumentFixture -and $Name -ne 'launchersettings') {
            $fixture = New-CaptureFixture $Directory -Animate:($Name -eq 'recording') -SecondaryDisplay:($Name -eq 'screenshot')
        }
        switch ($Name) {
            launchersettings { Test-LauncherSettings $session }
            resize { Test-Resize $session }
            hover { Test-Hover $session }
            screenshot { Test-Screenshot $session $fixture }
            recording { Test-Recording $session $fixture }
            editor { Test-Editor $session $fixture }
            annotations { Test-Annotations $session }
            canvaslatency { Test-CanvasLatency $session }
            erasercursor { Test-EraserCursor $session }
            canvaslatency4k {
                $null = Wait-ForValue 'the populated 4K editor fixture' {
                    Select-String -LiteralPath (Join-Path $Directory 'app.log') -SimpleMatch 'Verification canvas 3840x2160 with 500 root nodes'
                }
                Test-CanvasLatency $session
            }
        }
    } catch {
        if ($session -and !$session.App.HasExited) {
            try { Write-WindowTree $session.App (Join-Path $Directory 'failure-uia.json') }
            catch { Write-Warning "Could not dump the test window tree: $_" }
        }
        throw
    } finally {
        try {
            if ($session) {
                if ($Name -eq 'launchersettings' -and !$session.App.HasExited) {
                    [RuneShot.Verification.Native]::CloseTray($session.App.Id)
                }
                Stop-TestProcess $session.App
            }
        } finally {
            try {
                if ($fixture) { Stop-TestProcess $fixture.Process }
            } finally {
                if ($locked) { $desktopMutex.ReleaseMutex() }
                $desktopMutex.Dispose()
            }
        }
    }
}

Write-Host "Writing evidence to $runDirectory"
$setupError = $null
if ($desktop.Count) {
    try {
        . (Join-Path $PSScriptRoot 'Desktop.ps1')
        . (Join-Path $PSScriptRoot 'Cases.ps1')
        . (Join-Path $PSScriptRoot 'CanvasLatency.ps1')
        . (Join-Path $PSScriptRoot 'EraserCursor.ps1')
        [RuneShot.Verification.Native]::UsePhysicalPixels()
        if (!$Executable) {
            $target = Join-Path $appDirectory 'target\verification'
            $build = (New-Item -ItemType Directory -Path (Join-Path $runDirectory 'build')).FullName
            Write-Host 'Building the locked ReClip release for desktop tests...'
            Invoke-Cargo @('build', '--locked', '--release', '-p', 'runeshot-desktop', '--target-dir', ('"{0}"' -f $target)) $build
            $Executable = Join-Path $target 'release\reclip.exe'
        }
        $release = (Resolve-Path -LiteralPath $Executable).Path
        $checksum = (Get-FileHash -LiteralPath $release -Algorithm SHA256).Hash
        Write-Host "Testing $release"
        Write-Host "SHA-256 $checksum"
    } catch {
        $setupError = $_.Exception.Message
    }
}

foreach ($name in $selection) {
    $directory = (New-Item -ItemType Directory -Path (Join-Path $runDirectory $name)).FullName
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $status = 'passed'
    $errorMessage = $null
    $details = $null
    Write-Host "Running $name..."
    try {
        if ($name -eq 'workspace') {
            Invoke-Cargo @('test', '--locked', '--workspace', '--all-targets') $directory
        } elseif ($setupError) {
            $status = 'blocked'
            $errorMessage = $setupError
        } else {
            if ($name -eq 'recording') {
                $null = Get-Command ffmpeg.exe, ffprobe.exe -ErrorAction Stop
            }
            if ((Get-FileHash -LiteralPath $release -Algorithm SHA256).Hash -ne $checksum) {
                throw 'The selected executable was rebuilt during this run.'
            }
            $details = Invoke-DesktopCase $name $directory
            if ($name -eq 'erasercursor' -and $details.blocked) {
                $status = 'blocked'
                $errorMessage = $details.blocked
            }
        }
    } catch {
        $status = 'failed'
        $errorMessage = $_.Exception.Message
    }
    $entry = [pscustomobject]@{
        name = $name
        status = $status
        seconds = [Math]::Round($clock.Elapsed.TotalSeconds, 2)
        error = $errorMessage
        evidence = $directory
        details = $details
    }
    $results.Add($entry)
    $entry | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $directory 'result.json') -Encoding UTF8
    Write-Host "$($status.ToUpperInvariant()) $name ($($entry.seconds) s)"
    if ($errorMessage) { Write-Host "  $errorMessage" }
}

$summary = Join-Path $runDirectory 'summary.json'
[pscustomobject]@{ executable = $release; sha256 = $checksum; tests = @($results.ToArray()) } |
    ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $summary -Encoding UTF8
Write-Host "Results: $summary"
if ($results | Where-Object status -ne 'passed') { exit 1 }
exit 0
