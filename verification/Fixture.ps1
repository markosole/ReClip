param(
    [Parameter(Mandatory = $true)][string]$Title,
    [switch]$Animate,
    [switch]$SecondaryDisplay
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$window = New-Object System.Windows.Forms.Form
$window.Text = $Title
$window.StartPosition = 'Manual'
$display = [System.Windows.Forms.Screen]::PrimaryScreen
if ($SecondaryDisplay) {
    $secondary = [System.Windows.Forms.Screen]::AllScreens | Where-Object { !$_.Primary } |
        Sort-Object { $_.WorkingArea.Width * $_.WorkingArea.Height } -Descending | Select-Object -First 1
    if ($secondary) { $display = $secondary }
}
$window.Location = New-Object System.Drawing.Point(($display.WorkingArea.Left + 110), ($display.WorkingArea.Top + 230))
$window.ClientSize = New-Object System.Drawing.Size(480, 300)
$window.BackColor = [System.Drawing.Color]::FromArgb(24, 48, 68)

$script:position = 35
$window.Add_Paint({
    param($sender, $eventArgs)
    $eventArgs.Graphics.FillRectangle([System.Drawing.Brushes]::DeepSkyBlue, 24, 30, 60, 45)
    $eventArgs.Graphics.FillRectangle([System.Drawing.Brushes]::Gold, $script:position, 195, 28, 28)
})

$timer = New-Object System.Windows.Forms.Timer
if ($Animate) {
    $timer.Interval = 33
    $timer.Add_Tick({
        $script:position = 35 + ($script:position - 35 + 9) % 390
        $window.Invalidate()
    })
    $timer.Start()
}
try {
    [System.Windows.Forms.Application]::Run($window)
} finally {
    $timer.Dispose()
    $window.Dispose()
}
