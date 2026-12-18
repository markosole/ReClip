@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "RECLIP_CERT_THUMBPRINT=511C759853467D6BC85CD241CE667255C3B6E36C"
set "RECLIP_CERT_PATH=%~dp0artifacts\msix\development\ReClip-Development-%RECLIP_CERT_THUMBPRINT%.cer"

"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "if (!(Test-Path -LiteralPath $env:RECLIP_CERT_PATH -PathType Leaf)) { throw ('Certificate file not found. ' + $env:RECLIP_CERT_PATH) };" ^
    "$path = $env:RECLIP_CERT_PATH.Replace('''', '''''');" ^
    "$steps = @(" ^
        "'$ErrorActionPreference = ''Stop'';', '$path = ''{0}'';'," ^
        "'$certificate = [Security.Cryptography.X509Certificates.X509Certificate2]::new($path);'," ^
        "'if ($certificate.Thumbprint -ne ''{1}'') {{ throw ''The certificate thumbprint does not match the ReClip MSIX signer.'' }};'," ^
        "'& (Join-Path ([Environment]::SystemDirectory) ''certutil.exe'') -addstore TrustedPeople $path;'," ^
        "'exit $LASTEXITCODE');" ^
    "$command = ($steps -join ' ') -f $path, $env:RECLIP_CERT_THUMBPRINT;" ^
    "$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command));" ^
    "$process = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile', '-EncodedCommand', $encoded -Verb RunAs -Wait -PassThru;" ^
    "exit $process.ExitCode"
exit /b %errorlevel%
