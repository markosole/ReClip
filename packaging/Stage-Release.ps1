#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $Executable,
    [string] $OutputDirectory
)

$ErrorActionPreference = 'Stop'
$workspace = Split-Path -Parent $PSScriptRoot
$cargo = Get-Content -Raw -LiteralPath (Join-Path $workspace 'Cargo.toml')
$package = [regex]::Match($cargo, '(?ms)^\[workspace\.package\][^\S\r\n]*\r?\n(?<fields>.*?)(?=^\[|\z)')
$versionField = [regex]::Match($package.Groups['fields'].Value, '(?m)^version\s*=\s*"(?<version>[^"]+)"')
$version = $versionField.Groups['version'].Value
if ($version -cnotmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\z') {
    throw 'Set a stable major.minor.patch version in Cargo.toml before staging a release.'
}

$exe = Get-Item -LiteralPath $Executable
if ($exe.VersionInfo.ProductName -cne 'ReClip' -or
    $exe.VersionInfo.ProductVersion -cne $version -or
    $exe.VersionInfo.FileVersion -cne $version) {
    throw "Expected a ReClip executable built from Cargo version $version."
}
$reader = [System.Reflection.PortableExecutable.PEReader]::new($exe.OpenRead())
try {
    if ($reader.PEHeaders.CoffHeader.Machine -ne [System.Reflection.PortableExecutable.Machine]::Amd64) {
        throw 'Expected a Windows x64 executable.'
    }
} finally {
    $reader.Dispose()
}

if (!$OutputDirectory) {
    $OutputDirectory = Join-Path $workspace "artifacts/release/$version"
}
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if (Test-Path -LiteralPath $output) {
    throw "The release staging destination already exists: $output"
}
$parent = Split-Path -Parent $output
$null = [System.IO.Directory]::CreateDirectory($parent)
$stage = Join-Path $parent ('.reclip-release-' + [guid]::NewGuid().ToString('N'))

$filename = "ReClip_${version}_x64.exe"
$installerPath = "/downloads/$filename"
$landing = Join-Path $workspace 'landing'
$html = Get-Content -Raw -LiteralPath (Join-Path $landing 'index.html')
$installerLinks = '(data-installer href=")[^"]+(")'
$versionLabels = '(<span data-release-version>)[^<]+(</span>)'
if ($html -notmatch $installerLinks -or $html -notmatch $versionLabels) {
    throw 'Expected marked download links and version labels in landing/index.html.'
}
$html = $html -replace $installerLinks, ('${1}' + $installerPath.TrimStart('/') + '${2}')
$html = $html -replace $versionLabels, ('${1}' + $version + '${2}')

try {
    $null = [System.IO.Directory]::CreateDirectory((Join-Path $stage 'downloads'))
    $null = [System.IO.Directory]::CreateDirectory((Join-Path $stage 'version'))
    $artifact = Join-Path $stage "downloads/$filename"
    Copy-Item -LiteralPath $exe.FullName -Destination $artifact
    Copy-Item -LiteralPath $artifact -Destination (Join-Path $stage 'ReClip.exe')
    $hash = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText("$artifact.sha256", "$hash  $filename`n")
    Copy-Item -LiteralPath (Join-Path $landing 'public') -Destination $stage -Recurse
    Set-Content -LiteralPath (Join-Path $stage 'index.html') -Encoding utf8 -Value $html -NoNewline
    [ordered]@{ version = $version; installerPath = $installerPath } |
        ConvertTo-Json |
        Set-Content -LiteralPath (Join-Path $stage 'version/version.json') -Encoding utf8
    [System.IO.Directory]::Move($stage, $output)
} finally {
    if ([System.IO.Directory]::Exists($stage)) {
        [System.IO.Directory]::Delete($stage, $true)
    }
}

Write-Output "Staged ReClip $version in $output"
