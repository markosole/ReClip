#requires -Version 7.4
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2.0
. (Join-Path $PSScriptRoot 'Desktop.ps1')
[RuneShot.Verification.Native]::UsePhysicalPixels()

$app = Split-Path $PSScriptRoot -Parent
$runId = [guid]::NewGuid().ToString('N')
$output = (New-Item -ItemType Directory -Force (Join-Path $app "artifacts\verification\preview-audio-$runId")).FullName
$fixture = Join-Path $output 'preview-tones.mp4'
$ffmpegArgs = @(
    '-v', 'error', '-f', 'lavfi', '-i', 'color=c=royalblue:size=320x240:rate=30',
    '-f', 'lavfi', '-i', 'aevalsrc=0.075*sin(2*PI*750*t)|0.075*sin(2*PI*1250*t):sample_rate=48000',
    '-t', '4', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '192k', $fixture
)
& ffmpeg @ffmpegArgs
if ($LASTEXITCODE -ne 0) { throw 'Could not create stereo test fixture.' }

function Build-TestExecutable([string[]] $Arguments, [string] $Target) {
    $messages = & cargo @Arguments --locked --message-format=json
    if ($LASTEXITCODE -ne 0) { throw "Could not build $Target." }
    $artifact = $messages | ForEach-Object { ConvertFrom-Json -AsHashtable -InputObject $_ } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq $Target -and $_.executable } |
        Select-Object -Last 1
    if (!$artifact) { throw "Could not find the $Target executable." }
    $artifact.executable
}

Push-Location $app
try {
    $example = Build-TestExecutable @('build', '-p', 'runeshot-ui', '--example', 'preview_audio_probe') 'preview_audio_probe'
    $probe = Build-TestExecutable @('test', '-p', 'runeshot-platform-windows', '--lib', '--no-run') 'runeshot_platform_windows'
}
finally { Pop-Location }

foreach ($mode in @('playing', 'muted')) {
    $preview = $loopback = $null
    $ready = Join-Path $output "$mode.ready"
    $log = Join-Path $output "$mode-loopback.log"
    try {
        $previewOptions = @{
            FilePath = $example
            ArgumentList = '"{0}"' -f $fixture
            PassThru = $true
            WindowStyle = 'Hidden'
            RedirectStandardError = Join-Path $output "$mode-preview.log"
        }
        $preview = Start-Process @previewOptions
        $play = Wait-ForValue 'enabled Play button' {
            $item = Find-Control $preview 'Play'
            if ($item -and $item.Current.IsEnabled) { $item }
        } 20
        if ($mode -eq 'muted') {
            Press-Control $preview 'Mute'
            $null = Wait-Control $preview 'Unmute'
        }
        $variables = @{
            RUNESHOT_TEST_PLAYBACK_READY = $ready
            RUNESHOT_TEST_PLAYBACK_MUTED = $null
        }
        if ($mode -eq 'muted') { $variables.RUNESHOT_TEST_PLAYBACK_MUTED = '1' }
        $probeOptions = @{
            FilePath = $probe
            ArgumentList = @('native_preview_playback_reaches_default_output', '--ignored', '--nocapture')
            Environment = $variables
            PassThru = $true
            WindowStyle = 'Hidden'
            RedirectStandardOutput = "$log.stdout"
            RedirectStandardError = $log
        }
        $loopback = Start-Process @probeOptions
        $null = Wait-ForValue 'WASAPI loopback' { Test-Path -LiteralPath $ready }
        Invoke-Control $preview $play
        $null = Wait-Control $preview 'Pause'
        if (!$loopback.WaitForExit(10000) -or $loopback.ExitCode -ne 0) {
            throw "Preview audio check ($mode) failed. See $log."
        }
        Write-Host "$mode preview passed. $(Get-Content -LiteralPath $log -Raw)"
    }
    finally {
        if ($loopback) { Stop-TestProcess $loopback }
        if ($preview) { Stop-TestProcess $preview }
    }
}
