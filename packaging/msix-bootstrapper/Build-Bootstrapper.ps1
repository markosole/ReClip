[CmdletBinding()]
param(
    [string] $Package,
    [string] $OutputDirectory,
    [string] $InnoSetupCompiler,
    [switch] $RevealInExplorer
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Import-Module (Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1')
$packaging = Split-Path -Parent $PSScriptRoot
$app = Split-Path -Parent $packaging
. (Join-Path $packaging 'ReClip-Build.ps1')
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName System.Security

function Get-BootstrapperCompiler {
    $command = Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($command) { return $command.Source }

    $roots = @($env:ProgramFiles, ${env:ProgramFiles(x86)})
    if ($env:LOCALAPPDATA) { $roots += Join-Path $env:LOCALAPPDATA 'Programs' }
    foreach ($edition in 'Inno Setup 7', 'Inno Setup 6') {
        foreach ($root in ($roots | Where-Object { $_ } | Select-Object -Unique)) {
            $candidate = Join-Path $root "$edition\ISCC.exe"
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
        }
    }
    throw 'Install Inno Setup 6.3 or later or pass -InnoSetupCompiler with the path to ISCC.exe.'
}

function Read-DevelopmentPackage([string] $Path) {
    $archive = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        $manifestEntry = $archive.GetEntry('AppxManifest.xml')
        $signatureEntry = $archive.GetEntry('AppxSignature.p7x')
        if (!$manifestEntry -or !$signatureEntry) { throw 'Expected a signed MSIX with a package manifest.' }
        $reader = [IO.StreamReader]::new($manifestEntry.Open())
        try { [xml] $manifest = $reader.ReadToEnd() } finally { $reader.Dispose() }
        $buffer = [IO.MemoryStream]::new()
        $stream = $signatureEntry.Open()
        try {
            $stream.CopyTo($buffer)
            $signature = $buffer.ToArray()
        } finally {
            $stream.Dispose()
            $buffer.Dispose()
        }
    } finally { $archive.Dispose() }

    if ($signature.Length -lt 5 -or [Text.Encoding]::ASCII.GetString($signature, 0, 4) -ne 'PKCX') {
        throw 'The MSIX signature has an invalid header.'
    }
    $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
    $cms.Decode([byte[]]$signature[4..($signature.Length - 1)])
    $cms.CheckSignature($true)
    if ($cms.SignerInfos.Count -ne 1) { throw 'Expected one MSIX signer.' }

    $signer = $cms.SignerInfos[0].Certificate
    $identity = $manifest.Package.Identity
    if ($identity.Name -cne 'RuneShot.Desktop' -or
        $identity.ProcessorArchitecture -cne 'x64' -or
        $identity.Publisher -cne 'CN=RuneShot Development' -or
        $signer.Subject -cne $identity.Publisher -or $signer.Issuer -cne $signer.Subject) {
        throw 'Expected an x64 ReClip MSIX signed by the development certificate.'
    }
    $now = Get-Date
    if ($now -lt $signer.NotBefore -or $now -gt $signer.NotAfter) {
        throw 'The development certificate is outside its validity period.'
    }
    [pscustomobject]@{
        Version = [version] $identity.Version
        Certificate = $signer.Export([Security.Cryptography.X509Certificates.X509ContentType]::Cert)
    }
}

if (!$Package) {
    $sourceDirectory = Join-Path $app 'artifacts\msix\development'
    $latest = Get-ChildItem -LiteralPath $sourceDirectory -Filter 'ReClip_*_x64-setup.msix' -File -ErrorAction SilentlyContinue |
        Where-Object Name -Match '^ReClip_\d+(\.\d+){2,3}_x64-setup\.msix$' |
        Sort-Object { [version]($_.Name.Split('_')[1]) } -Descending | Select-Object -First 1
    if (!$latest) { throw 'Run build-msix.bat first or pass -Package with the path to a signed ReClip development MSIX.' }
    $Package = $latest.FullName
}
$Package = (Resolve-Path -LiteralPath $Package).Path
$compiler = if ($InnoSetupCompiler) {
    (Resolve-Path -LiteralPath $InnoSetupCompiler).Path
} else {
    Get-BootstrapperCompiler
}
if (!$OutputDirectory) { $OutputDirectory = Join-Path $app 'artifacts\msix-bootstrapper' }
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$null = [IO.Directory]::CreateDirectory($output)
$stageName = '.reclip-bootstrapper-' + [guid]::NewGuid().ToString('N')
$stage = Join-Path $output $stageName
$null = [IO.Directory]::CreateDirectory($stage)
try {
    $payload = Join-Path $stage 'payload.msix'
    $certificate = Join-Path $stage 'development.cer'
    Copy-Item -LiteralPath $Package -Destination $payload
    $metadata = Read-DevelopmentPackage $payload
    [IO.File]::WriteAllBytes($certificate, $metadata.Certificate)
    $version = if ($metadata.Version.Revision -eq 0) { $metadata.Version.ToString(3) } else { $metadata.Version.ToString() }
    $packageHash = (Get-FileHash -LiteralPath $payload -Algorithm SHA256).Hash
    $certificateHash = (Get-FileHash -LiteralPath $certificate -Algorithm SHA256).Hash
    Invoke-BuildTool $compiler @("/DAppVersion=$version", "/DPayloadPath=$payload",
        "/DCertificatePath=$certificate", "/DPackageHash=$packageHash", "/DCertificateHash=$certificateHash",
        "/O$stage", (Join-Path $PSScriptRoot 'ReClip-Msix-Bootstrapper.iss'))

    $name = "ReClip_${version}_x64.exe"
    $compiled = Join-Path $stage $name
    $destination = Join-Path $output $name
    if ([IO.File]::Exists($destination)) {
        [IO.File]::Replace($compiled, $destination, (Join-Path $stage 'previous.exe'))
    } else {
        [IO.File]::Move($compiled, $destination)
    }
} finally {
    $resolved = (Resolve-Path -LiteralPath $stage).Path
    if ($resolved -eq (Join-Path $output $stageName) -and $stageName -match '^\.reclip-bootstrapper-[0-9a-f]{32}$') {
        [IO.Directory]::Delete($resolved, $true)
    }
}

Write-Host "Development MSIX setup: $destination"
if ($RevealInExplorer) { Invoke-Item -LiteralPath $output }
