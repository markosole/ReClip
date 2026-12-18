[CmdletBinding()]
param(
    [string] $Executable,
    [string] $OutputDirectory,
    [string] $InnoSetupCompiler,
    [switch] $RevealInExplorer
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'ReClip-Build.ps1')

function Get-InnoSetupCompiler {
    $command = Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($command) { return $command.Source }

    $roots = @($env:ProgramFiles, ${env:ProgramFiles(x86)})
    if ($env:LOCALAPPDATA) { $roots += Join-Path $env:LOCALAPPDATA 'Programs' }
    foreach ($edition in @('Inno Setup 7', 'Inno Setup 6')) {
        foreach ($root in ($roots | Where-Object { $_ } | Select-Object -Unique)) {
            $candidate = Join-Path $root "$edition\ISCC.exe"
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
        }
    }
    throw 'Install Inno Setup 6.3 or later or pass -InnoSetupCompiler with the path to ISCC.exe.'
}

$appDirectory = Split-Path -Parent $PSScriptRoot
$compiler = if ($InnoSetupCompiler) {
    (Resolve-Path -LiteralPath $InnoSetupCompiler).Path
} else {
    Get-InnoSetupCompiler
}
if (!$Executable) { $Executable = Build-ReClipExecutable $appDirectory }
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$version = Get-ReClipExecutableVersion $Executable

if (!$OutputDirectory) { $OutputDirectory = Join-Path $appDirectory 'artifacts\local' }
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$null = [IO.Directory]::CreateDirectory($output)
$stageName = '.reclip-local-' + [guid]::NewGuid().ToString('N')
$stage = Join-Path $output $stageName
$null = [IO.Directory]::CreateDirectory($stage)

$setupName = "ReClip_${version}_x64-setup.exe"
try {
    $portable = Join-Path $stage 'ReClip.exe'
    Copy-Item -LiteralPath $Executable -Destination $portable
    Invoke-BuildTool $compiler @("/DAppVersion=$version", "/DAppExecutable=$portable",
        "/O$stage", (Join-Path $PSScriptRoot 'ReClip.iss'))
    $setup = Join-Path $stage $setupName
    if (!(Test-Path -LiteralPath $setup -PathType Leaf)) {
        throw 'Inno Setup did not produce the expected versioned installer.'
    }

    foreach ($name in @('ReClip.exe', $setupName)) {
        $source = Join-Path $stage $name
        $destination = Join-Path $output $name
        if ([IO.File]::Exists($destination)) {
            [IO.File]::Replace($source, $destination, (Join-Path $stage "$name.previous"))
        } else {
            [IO.File]::Move($source, $destination)
        }
    }
} finally {
    if ([IO.Directory]::Exists($stage)) {
        $resolved = (Resolve-Path -LiteralPath $stage).Path
        if ($resolved -eq (Join-Path $output $stageName) -and $stageName -match '^\.reclip-local-[a-f0-9]{32}$') {
            [IO.Directory]::Delete($resolved, $true)
        }
    }
}

Write-Host "Portable executable: $(Join-Path $output 'ReClip.exe')"
Write-Host "Setup executable: $(Join-Path $output $setupName)"
if ($RevealInExplorer) { Invoke-Item -LiteralPath $output }
