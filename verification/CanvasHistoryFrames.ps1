# Compares the GPU-rendered capture area one 60 Hz frame after each input sequence.
param(
    [string]$Executable = (Join-Path $PSScriptRoot '../target/debug/runeshot-ui.exe'),
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '../target/history-frames')
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$exe = (Resolve-Path -LiteralPath $Executable).Path
$directory = [IO.Directory]::CreateDirectory($OutputDirectory).FullName

function Get-CanvasHash([string]$Path) {
    $bitmap = [Drawing.Bitmap]::new($Path)
    try {
        # Entire displayed screenshot inside the image edges in the 1280 x 800 fixture.
        $rect = [Drawing.Rectangle]::new(17, 143, 950, 534)
        $bits = $bitmap.LockBits($rect, [Drawing.Imaging.ImageLockMode]::ReadOnly, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {
            $row = $rect.Width * 4
            $bytes = [byte[]]::new($row * $rect.Height)
            for ($y = 0; $y -lt $rect.Height; $y++) {
                [Runtime.InteropServices.Marshal]::Copy([IntPtr]::Add($bits.Scan0, $bits.Stride * $y), $bytes, $row * $y, $row)
            }
            [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
        } finally { $bitmap.UnlockBits($bits) }
    } finally { $bitmap.Dispose() }
}

$stroke = @(
    @{t=0.080; type='down'; x=310; y=290},
    @{t=0.090; type='move'; x=450; y=410},
    @{t=0.100; type='move'; x=474; y=310},
    @{t=0.110; type='move'; x=530; y=440},
    @{t=0.120; type='up'; x=590; y=335}
)
$undo = $stroke + @{t=0.200; type='tap'; key='undo'; hold=0}
$redo = $undo + @{t=0.233; type='tap'; key='redo'; hold=0}
$events = [ordered]@{ original=@(); stroke=$stroke; undone=$undo; redone=$redo }
$times = @{ original='0.15'; stroke='0.15'; undone='0.217'; redone='0.250' }
$hashes = [ordered]@{}
foreach ($name in $events.Keys) {
    $script = Join-Path $directory "$name.json"
    $snap = Join-Path $directory "$name.png"
    ConvertTo-Json -InputObject $events[$name] -Compress | Set-Content -LiteralPath $script -Encoding ascii
    & $exe --scene ink-fixture --size 1280x800 --scale 1 --theme dark --script $script --at $times[$name] --snap $snap *> (Join-Path $directory "$name.log")
    if ($LASTEXITCODE -ne 0) { throw "$name snapshot failed. See $directory/$name.log." }
    $hashes[$name] = Get-CanvasHash $snap
}
$summary = [ordered]@{
    executableSha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash
    canvasSha256 = $hashes
    strokeVisible = $hashes.original -ne $hashes.stroke
    undoRestored = $hashes.original -eq $hashes.undone
    redoRestored = $hashes.stroke -eq $hashes.redone
}
$summary | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $directory 'summary.json')
if (!$summary.strokeVisible -or !$summary.undoRestored -or !$summary.redoRestored) {
    throw "Displayed history frames differ. See $directory/summary.json."
}
Write-Output "Displayed history frames match. See $directory/summary.json."
