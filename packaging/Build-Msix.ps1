[CmdletBinding()]
param(
    [ValidatePattern('^[0-9a-fA-F]{40}$')]
    [string] $Thumbprint,
    [switch] $MachineCertificate,
    [string] $TimestampUrl,
    [string] $Version,
    [string] $Executable,
    [string] $OutputDirectory,
    [switch] $RevealInExplorer
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Import-Module (Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')

function Invoke-BuildTool([string] $Tool, [string[]] $Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$([IO.Path]::GetFileName($Tool)) failed with exit code $LASTEXITCODE."
    }
}

function Get-SdkToolDirectory {
    $roots = 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots'
    $kits = Get-ItemPropertyValue $roots -Name KitsRoot10 -ErrorAction SilentlyContinue
    if ($kits) {
        $sdk = Get-ChildItem (Join-Path $kits 'bin') -Directory |
            Where-Object {
                $_.Name -match '^10\.\d+\.\d+\.\d+$' -and
                (Test-Path (Join-Path $_.FullName 'x64\MakeAppx.exe')) -and
                (Test-Path (Join-Path $_.FullName 'x64\MakePri.exe')) -and
                (Test-Path (Join-Path $_.FullName 'x64\SignTool.exe'))
            } | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
        if ($sdk) { return (Join-Path $sdk.FullName 'x64') }
    }
    throw 'Install a Windows 11 SDK with MakeAppx, MakePri, and SignTool, then rerun build-msix.bat.'
}

function Assert-X64Executable([string] $Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Missing Windows executable header.' }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'The MSIX requires an x64 Windows executable.'
        }
    }
    finally { $reader.Dispose() }
}

function Confirm-PackageSigner([string] $Path, [string] $ExpectedThumbprint) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    Add-Type -AssemblyName System.Security
    $package = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        $entry = $package.GetEntry('AppxSignature.p7x')
        if (!$entry) { throw 'The signed MSIX is missing AppxSignature.p7x.' }
        $bytes = [IO.MemoryStream]::new()
        $signature = $entry.Open()
        try {
            $signature.CopyTo($bytes)
            $blob = $bytes.ToArray()
        }
        finally {
            $signature.Dispose()
            $bytes.Dispose()
        }
        if ($blob.Length -lt 5 -or [Text.Encoding]::ASCII.GetString($blob, 0, 4) -ne 'PKCX') {
            throw 'The MSIX signature has an invalid header.'
        }
        $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
        $cms.Decode([byte[]]$blob[4..($blob.Length - 1)])
        # Verify the signature without adding the development certificate to a trust store.
        $cms.CheckSignature($true)
        if ($cms.SignerInfos.Count -ne 1 -or $cms.SignerInfos[0].Certificate.Thumbprint -ne $ExpectedThumbprint) {
            throw 'The MSIX signer does not match the requested certificate.'
        }
    }
    finally { $package.Dispose() }
}

$appDirectory = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$stageDirectory = $null
$temporaryPackage = $null
try {
    if ($MachineCertificate -and !$Thumbprint) {
        throw '-MachineCertificate requires -Thumbprint.'
    }
    $sdk = Get-SdkToolDirectory
    if (!$Version) {
        $workspacePackage = (Get-Content (Join-Path $appDirectory 'Cargo.toml') -Raw) -split '(?m)^\[workspace\.package\]\s*$', 2
        if ($workspacePackage.Count -ne 2 -or $workspacePackage[1] -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
            throw 'Specify a four-part MSIX version with -Version.'
        }
        $Version = "$($Matches[1]).0"
    }
    if ($Version -notmatch '^\d{1,5}(\.\d{1,5}){3}$' -or
        [version]$Version -eq [version]'0.0.0.0' -or
        @($Version.Split('.') | Where-Object { [int]$_ -gt 65535 }).Count -gt 0) {
        throw 'The MSIX version must have four parts from 0 through 65535 and cannot be 0.0.0.0.'
    }
    if (!$Executable) {
        $targetDirectory = Join-Path $appDirectory 'target\msix'
        $previousFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$previousFlags -C target-feature=+crt-static".Trim()
        Push-Location $appDirectory
        try {
            Invoke-BuildTool 'cargo' @('build', '--locked', '--release', '-p', 'runeshot-desktop',
                '--target', 'x86_64-pc-windows-msvc', '--target-dir', $targetDirectory)
        }
        finally {
            Pop-Location
            $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $previousFlags
        }
        $Executable = Join-Path $targetDirectory 'x86_64-pc-windows-msvc\release\reclip.exe'
    }
    $Executable = (Resolve-Path -LiteralPath $Executable).Path
    Assert-X64Executable $Executable

    $development = !$Thumbprint
    $store = if ($MachineCertificate) { 'Cert:\LocalMachine\My' } else { 'Cert:\CurrentUser\My' }
    $now = Get-Date
    if ($development) {
        $certificate = Get-ChildItem $store | Where-Object {
            $_.Subject -eq 'CN=RuneShot Development' -and $_.Subject -eq $_.Issuer -and
            $_.FriendlyName -eq 'RuneShot MSIX Development' -and $_.HasPrivateKey -and
            $_.NotBefore -le $now -and $_.NotAfter -gt $now
        } | Sort-Object NotAfter -Descending | Select-Object -First 1
        if (!$certificate) {
            $certOptions = @{
                Type = 'CodeSigningCert'
                Subject = 'CN=RuneShot Development'
                FriendlyName = 'RuneShot MSIX Development'
                KeyExportPolicy = 'NonExportable'
                CertStoreLocation = $store
            }
            $certificate = New-SelfSignedCertificate @certOptions
        }
    }
    else {
        $certificate = Get-Item -LiteralPath (Join-Path $store $Thumbprint)
    }
    $now = Get-Date
    if (!$certificate.HasPrivateKey -or $certificate.NotBefore -gt $now -or $certificate.NotAfter -le $now) {
        throw 'The selected certificate must be valid and have an accessible signing key.'
    }

    if (!$OutputDirectory) { $OutputDirectory = Join-Path $appDirectory 'artifacts\msix' }
    $stageParent = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
    $stageName = '.runeshot-msix-' + [guid]::NewGuid().ToString('N')
    $stageDirectory = (New-Item -ItemType Directory -Path (Join-Path $stageParent $stageName)).FullName
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'Assets') -Destination $stageDirectory -Recurse
    Copy-Item -LiteralPath $Executable -Destination (Join-Path $stageDirectory 'ReClip.exe')
    [xml]$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'AppxManifest.xml') -Raw
    $manifest.Package.Identity.SetAttribute('Publisher', $certificate.Subject)
    $manifest.Package.Identity.SetAttribute('Version', $Version)
    $manifestPath = Join-Path $stageDirectory 'AppxManifest.xml'
    $manifest.Save($manifestPath)
    Invoke-BuildTool (Join-Path $sdk 'MakePri.exe') @('new', '/pr', $stageDirectory,
        '/cf', (Join-Path $PSScriptRoot 'priconfig.xml'), '/mn', $manifestPath,
        '/of', (Join-Path $stageDirectory 'resources.pri'))

    $suffix = if ($development) { '-development' } else { '' }
    $packageName = "ReClip-$Version-x64$suffix.msix"
    $temporaryPackage = Join-Path $stageParent "$stageName.msix"
    Invoke-BuildTool (Join-Path $sdk 'MakeAppx.exe') @('pack', '/d', $stageDirectory, '/p', $temporaryPackage, '/h', 'SHA256')
    $signArguments = @('sign', '/fd', 'SHA256', '/s', 'My', '/sha1', $certificate.Thumbprint)
    if ($MachineCertificate) { $signArguments += '/sm' }
    if ($TimestampUrl) { $signArguments += @('/tr', $TimestampUrl, '/td', 'SHA256') }
    Invoke-BuildTool (Join-Path $sdk 'SignTool.exe') ($signArguments + $temporaryPackage)
    Confirm-PackageSigner $temporaryPackage $certificate.Thumbprint
    if (!$development) {
        Invoke-BuildTool (Join-Path $sdk 'SignTool.exe') @('verify', '/pa', $temporaryPackage)
    }
    $destination = Join-Path $stageParent $packageName
    if ([IO.File]::Exists($destination)) {
        [IO.File]::Replace($temporaryPackage, $destination, (Join-Path $stageDirectory 'previous.msix'))
    }
    else {
        [IO.File]::Move($temporaryPackage, $destination)
    }
    Write-Host "Signed MSIX: $destination"
    if ($development) {
        $publicCert = Join-Path $stageParent "ReClip-Development-$($certificate.Thumbprint).cer"
        Export-Certificate -Cert $certificate -FilePath $publicCert -Force | Out-Null
        Write-Host "Development public certificate: $publicCert"
        $trustedSigner = Join-Path 'Cert:\LocalMachine\TrustedPeople' $certificate.Thumbprint
        if (!(Test-Path -LiteralPath $trustedSigner)) {
            Write-Warning 'The development signer is missing from Local Computer > Trusted People. To trust it for MSIX installation, run this command as administrator on the test PC.'
            Write-Host ('certutil.exe -addstore TrustedPeople "{0}"' -f $publicCert)
        }
    }
}
finally {
    if ($temporaryPackage -and (Test-Path -LiteralPath $temporaryPackage)) {
        Remove-Item -LiteralPath $temporaryPackage
    }
    if ($stageDirectory -and (Test-Path -LiteralPath $stageDirectory)) {
        $resolved = (Resolve-Path -LiteralPath $stageDirectory).Path
        if ($resolved -eq (Join-Path $stageParent $stageName) -and $stageName -match '^\.runeshot-msix-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $resolved -Recurse
        }
    }
}

if ($RevealInExplorer) {
    Invoke-Item -LiteralPath $stageParent
}
