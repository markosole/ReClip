[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidatePattern('^ReClip_[0-9]+(\.[0-9]+){2,3}_x64-setup\.msix\z')]
    [string] $PackageName,
    [Parameter(Mandatory)]
    [ValidatePattern('^[0-9a-fA-F]{64}\z')]
    [string] $PackageHash,
    [Parameter(Mandatory)]
    [ValidatePattern('^[0-9a-fA-F]{64}\z')]
    [string] $CertificateHash,
    [Parameter(Mandatory)]
    [string] $ErrorLog
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Test-MachineTrust([string] $Thumbprint) {
    $store = [Security.Cryptography.X509Certificates.X509Store]::new('TrustedPeople', 'LocalMachine')
    try {
        $store.Open([Security.Cryptography.X509Certificates.OpenFlags]::ReadOnly)
        $matches = $store.Certificates.Find(
            [Security.Cryptography.X509Certificates.X509FindType]::FindByThumbprint, $Thumbprint, $false)
        $matches.Count -gt 0
    } finally { $store.Dispose() }
}

try {
    Import-Module (Join-Path $PSHOME 'Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1')
    $certificateBytes = [IO.File]::ReadAllBytes((Join-Path $PSScriptRoot 'development.cer'))
    $sha256 = [Security.Cryptography.SHA256]::Create()
    try {
        $actualHash = [BitConverter]::ToString($sha256.ComputeHash($certificateBytes)).Replace('-', '')
    } finally { $sha256.Dispose() }
    if ($actualHash -ne $CertificateHash) { throw 'The bundled certificate failed its integrity check.' }
    $certificate = [Security.Cryptography.X509Certificates.X509Certificate2]::new($certificateBytes)
    $now = Get-Date
    if ($now -lt $certificate.NotBefore -or $now -gt $certificate.NotAfter) {
        throw 'The bundled certificate is outside its validity period.'
    }

    # App Installer can read the source after Setup exits. Keep it outside Inno's extraction folder.
    $cache = Join-Path ([IO.Path]::GetTempPath()) "ReClipDevelopmentMSIX\$PackageHash"
    $null = [IO.Directory]::CreateDirectory($cache)
    $installer = Join-Path $cache $PackageName
    if (!(Test-Path -LiteralPath $installer -PathType Leaf)) {
        $stagedPackage = Join-Path $cache ([guid]::NewGuid().ToString('N') + '.tmp')
        try {
            Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'payload.msix') -Destination $stagedPackage
            if ((Get-FileHash -LiteralPath $stagedPackage -Algorithm SHA256).Hash -ne $PackageHash) {
                throw 'The bundled MSIX failed its integrity check.'
            }
            try { [IO.File]::Move($stagedPackage, $installer) }
            catch [IO.IOException] {
                if (!(Test-Path -LiteralPath $installer -PathType Leaf)) { throw }
            }
        } finally {
            if ([IO.File]::Exists($stagedPackage)) { [IO.File]::Delete($stagedPackage) }
        }
    }
    if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ne $PackageHash) {
        throw 'The cached MSIX failed its integrity check.'
    }

    if (!(Test-MachineTrust $certificate.Thumbprint)) {
        # Send verified public certificate bytes to the elevated process without running an extracted script there.
        $command = @'
$ErrorActionPreference = 'Stop'
$certificate = [Security.Cryptography.X509Certificates.X509Certificate2]::new([Convert]::FromBase64String('__RECLIP_CERT__'))
$store = [Security.Cryptography.X509Certificates.X509Store]::new('TrustedPeople', 'LocalMachine')
try {
    $store.Open([Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
    $store.Add($certificate)
} finally { $store.Dispose() }
'@
        $command = $command.Replace('__RECLIP_CERT__', [Convert]::ToBase64String($certificateBytes))
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
        $elevated = @{
            FilePath = Join-Path $PSHOME 'powershell.exe'
            Verb = 'RunAs'
            WindowStyle = 'Hidden'
            ArgumentList = '-NoProfile', '-EncodedCommand', $encoded
            Wait = $true
            PassThru = $true
        }
        $import = Start-Process @elevated
        if ($import.ExitCode -ne 0 -or !(Test-MachineTrust $certificate.Thumbprint)) {
            throw 'Windows could not import the ReClip development certificate into Local Computer > Trusted People.'
        }
    }

    Invoke-Item -LiteralPath $installer
} catch {
    [IO.File]::WriteAllText($ErrorLog, $_.Exception.Message)
    exit 1
}
