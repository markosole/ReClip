function Invoke-BuildTool([string] $Tool, [string[]] $Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$([IO.Path]::GetFileName($Tool)) failed with exit code $LASTEXITCODE."
    }
}

function Build-ReClipExecutable([string] $AppDirectory) {
    $target = 'x86_64-pc-windows-msvc'
    $targetDirectory = if ($env:CARGO_TARGET_DIR) {
        $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($env:CARGO_TARGET_DIR)
    } else {
        Join-Path $AppDirectory 'target'
    }
    $previousFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
    Push-Location -LiteralPath $AppDirectory
    try {
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$previousFlags -C target-feature=+crt-static".Trim()
        Invoke-BuildTool 'cargo' @('build', '--locked', '--release', '--target', $target,
            '--target-dir', $targetDirectory, '-p', 'runeshot-desktop', '--bin', 'reclip') |
            Out-Host
    } finally {
        Pop-Location
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $previousFlags
    }
    Join-Path $targetDirectory "$target\release\reclip.exe"
}

function Get-ReClipExecutableVersion([string] $Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Missing Windows executable header.' }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Expected an x64 Windows executable.'
        }
    } finally {
        $reader.Dispose()
    }
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($info.ProductName -cne 'ReClip' -or
        $info.ProductVersion -cnotmatch '^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\z' -or
        $info.FileVersion -cne $info.ProductVersion -or
        @($info.ProductVersion.Split('.') | Where-Object { [int]$_ -gt 65535 }).Count -gt 0) {
        throw 'Expected a ReClip executable with a stable major.minor.patch version.'
    }
    $info.ProductVersion
}
