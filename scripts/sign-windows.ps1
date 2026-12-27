<#
.SYNOPSIS
    Signs the merna Windows executables with an Authenticode code-signing certificate.

.DESCRIPTION
    Windows only trusts a publisher when the executable carries an Authenticode signature from a
    certificate issued by a trusted Certification Authority (an OV/EV code-signing certificate, or
    Azure Trusted Signing). Without one, SmartScreen shows "Windows protected your PC" / "Unknown
    publisher" for any freshly downloaded binary, however it was built.

    This script signs with either
      * a PFX/P12 file:      -Pfx cert.pfx [-Password ...]   (or the MERNA_PFX_PASSWORD env var), or
      * a certificate in the Windows certificate store (CurrentUser\My or LocalMachine\My):
                             -Thumbprint <sha1 thumbprint>
    and then verifies the signature with `signtool verify /pa`. The timestamp authority makes the
    signature stay valid after the certificate expires.

    Example:
        # after building / staging dist\merna-<ver>-windows-x64
        .\scripts\sign-windows.ps1 -Pfx .\certs\merna.pfx -Files dist\merna-*-windows-x64\merna.exe, dist\merna-*-windows-x64\merna-gui.exe
        # then re-zip the dist folder (the .zip itself is not signed; the executables inside are)

.NOTES
    Requires signtool.exe (Windows SDK, or run from a Developer PowerShell) and a code-signing
    certificate with a private key. Linux and macOS builds do not use Authenticode: macOS needs an
    Apple Developer ID signature + notarization on a Mac (codesign / notarytool).
#>
[CmdletBinding(DefaultParameterSetName = 'Pfx')]
param(
    # PFX/P12 file holding the code-signing certificate and its private key.
    [Parameter(ParameterSetName = 'Pfx', Mandatory)]
    [string]$Pfx,

    # Password for the PFX. Defaults to $env:MERNA_PFX_PASSWORD; leave empty for a password-less PFX.
    [Parameter(ParameterSetName = 'Pfx')]
    [string]$Password = $env:MERNA_PFX_PASSWORD,

    # SHA-1 thumbprint of a code-signing certificate in CurrentUser\My or LocalMachine\My.
    [Parameter(ParameterSetName = 'Store', Mandatory)]
    [string]$Thumbprint,

    # RFC 3161 timestamp server (default: DigiCert).
    [string]$TimestampUrl = 'http://timestamp.digicert.com',

    # Executables to sign. Defaults to target\release\merna.exe and target\release\merna-gui.exe.
    [string[]]$Files = @(),

    # Description shown in the UAC / signature dialog.
    [string]$Description = 'merna - Minecraft world generator',

    # Skip the `signtool verify /pa` check after signing.
    [switch]$SkipVerify
)

$ErrorActionPreference = 'Stop'

function Find-SignTool {
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $roots = @(
        (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'),
        (Join-Path $env:ProgramFiles 'Windows Kits\10\bin')
    )
    foreach ($root in $roots) {
        if (-not (Test-Path $root)) { continue }
        $hit = Get-ChildItem $root -Directory |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
            Where-Object { Test-Path $_ } |
            Select-Object -First 1
        if ($hit) { return $hit }
    }
    throw 'signtool.exe was not found. Install the Windows SDK (App Certification Kit) or run from a Developer PowerShell.'
}

$repo = Split-Path -Parent $PSScriptRoot
if ($Files.Count -eq 0) {
    $Files = @(
        (Join-Path $repo 'target\release\merna.exe'),
        (Join-Path $repo 'target\release\merna-gui.exe')
    )
}
$resolved = @()
foreach ($f in $Files) {
    if (-not (Test-Path -LiteralPath $f)) { throw "executable not found: $f" }
    $resolved += (Resolve-Path -LiteralPath $f).Path
}

if ($PSCmdlet.ParameterSetName -eq 'Pfx') {
    if (-not (Test-Path -LiteralPath $Pfx)) { throw "PFX not found: $Pfx" }
    $Pfx = (Resolve-Path -LiteralPath $Pfx).Path
}

$signtool = Find-SignTool
Write-Host "signtool: $signtool"

foreach ($file in $resolved) {
    $signArgs = @('sign', '/fd', 'SHA256', '/d', $Description, '/tr', $TimestampUrl, '/td', 'SHA256')
    if ($PSCmdlet.ParameterSetName -eq 'Pfx') {
        $signArgs += @('/f', $Pfx)
        if ($Password) { $signArgs += @('/p', $Password) }
    } else {
        $signArgs += @('/sha1', ($Thumbprint -replace '\s', ''))
    }
    $signArgs += $file
    Write-Host "signing $file"
    & $signtool @signArgs
    if ($LASTEXITCODE -ne 0) { throw "signtool sign failed for $file (exit $LASTEXITCODE)" }
}

if (-not $SkipVerify) {
    foreach ($file in $resolved) {
        Write-Host "verifying $file"
        & $signtool verify /pa /v $file
        if ($LASTEXITCODE -ne 0) { throw "signtool verify failed for $file (exit $LASTEXITCODE)" }
    }
}
Write-Host 'done: signed and verified.' -ForegroundColor Green
