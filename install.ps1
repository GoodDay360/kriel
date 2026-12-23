<#
.SYNOPSIS
Installs the Kriel single-file Windows binary into a local directory.

.DESCRIPTION
Copies kriel.exe to an install directory and creates <InstallDir>\.env from
backend\.env.template if it does not exist yet. Existing .env is never
overwritten. No network access is used.

Does not modify the firewall or install a Windows service; it prints the
commands to run afterwards from an elevated PowerShell.

.PARAMETER BinaryPath
Path to the kriel.exe binary to install (release binary or a local build).

.PARAMETER InstallDir
Destination directory. Default: $env:ProgramFiles\Kriel (needs Administrator).
For a per-user install without elevation, pass e.g. "$env:LOCALAPPDATA\Programs\Kriel".

.PARAMETER TemplatePath
Path to backend\.env.template. If omitted it is looked up in .\backend\,
next to this script, and next to the binary.

.EXAMPLE
.\install.ps1 .\kriel.exe
.EXAMPLE
.\install.ps1 .\kriel.exe "$env:LOCALAPPDATA\Programs\Kriel"
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0, HelpMessage = "Path to kriel.exe")]
    [string]$BinaryPath,

    [Parameter(Position = 1)]
    [string]$InstallDir = (Join-Path $env:ProgramFiles "Kriel"),

    [Parameter(Position = 2)]
    [string]$TemplatePath
)

$ErrorActionPreference = "Stop"

function Fail([string]$Message) {
    Write-Host "error: $Message" -ForegroundColor Red
    exit 1
}

if (-not (Test-Path -LiteralPath $BinaryPath -PathType Leaf)) {
    Fail "binary not found: $BinaryPath"
}
$binaryFull = (Resolve-Path -LiteralPath $BinaryPath).Path

if (-not [System.IO.Path]::IsPathRooted($InstallDir)) {
    $InstallDir = Join-Path (Get-Location).Path $InstallDir
}
$InstallDir = [System.IO.Path]::GetFullPath($InstallDir)

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
$isAdmin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

try {
    if (-not (Test-Path -LiteralPath $InstallDir -PathType Container)) {
        New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    }
} catch {
    Fail "cannot create $InstallDir ($($_.Exception.Message)). Run PowerShell as Administrator, or choose a writable directory such as `"$env:LOCALAPPDATA\Programs\Kriel`"."
}

if (-not (Test-Path -LiteralPath $InstallDir -PathType Container)) {
    Fail "install path is not a directory: $InstallDir"
}

# --- Binary ---------------------------------------------------------------
$exeDest = Join-Path $InstallDir "kriel.exe"
$sourceFull = $binaryFull
if ([string]::Equals($sourceFull, $exeDest, [System.StringComparison]::OrdinalIgnoreCase)) {
    Write-Host "Binary already at $exeDest"
} else {
    try {
        Copy-Item -LiteralPath $sourceFull -Destination $exeDest -Force
    } catch {
        Fail "cannot copy binary to $exeDest ($($_.Exception.Message)). Run PowerShell as Administrator or choose a writable directory."
    }
    Write-Host "Installed $exeDest"
}

# --- Configuration --------------------------------------------------------
$envDest = Join-Path $InstallDir ".env"
if (Test-Path -LiteralPath $envDest -PathType Leaf) {
    Write-Host "Keeping existing $envDest"
} else {
    $template = $null
    if ($TemplatePath) {
        if (-not (Test-Path -LiteralPath $TemplatePath -PathType Leaf)) {
            Fail "env template not found: $TemplatePath"
        }
        $template = (Resolve-Path -LiteralPath $TemplatePath).Path
    } else {
        $candidates = @(
            (Join-Path $PSScriptRoot "backend\.env.template"),
            (Join-Path (Get-Location).Path "backend\.env.template"),
            (Join-Path $PSScriptRoot ".env.template"),
            (Join-Path (Split-Path -Parent $sourceFull) "backend\.env.template"),
            (Join-Path (Split-Path -Parent $sourceFull) ".env.template")
        )
        foreach ($candidate in $candidates) {
            if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
                $template = (Resolve-Path -LiteralPath $candidate).Path
                break
            }
        }
    }
    if (-not $template) {
        Fail "could not find backend\.env.template; pass its path with -TemplatePath"
    }
    Copy-Item -LiteralPath $template -Destination $envDest
    Write-Host "Created $envDest from $template"
}

if (-not $isAdmin) {
    Write-Host ""
    Write-Host "Note: you are not running elevated (Administrator). The files are installed, but"
    Write-Host "installing a Windows service and adding firewall rules need an elevated PowerShell." -ForegroundColor Yellow
}

Write-Host ""
Write-Host "Kriel installed in $InstallDir"
Write-Host ""
Write-Host "Next steps:"
Write-Host "  1. Edit $envDest (review KRIEL_SERVER_HOST/KRIEL_SERVER_PORT and the port ranges; optionally"
Write-Host "     set KRIEL_ADMIN_PASSWORD for the first run). It can contain secrets, so keep"
Write-Host "     its NTFS permissions restricted."
Write-Host "  2. Try it in the foreground:"
Write-Host "       & '$exeDest'"
Write-Host "     Then open http://127.0.0.1:8080"
Write-Host "  3. Open the public app port range once in Windows Firewall (default 4000-4099;"
Write-Host "     Kriel never changes firewall rules itself). Run in an elevated PowerShell:"
Write-Host "       New-NetFirewallRule -DisplayName 'Kriel apps' -Direction Inbound -Protocol TCP -LocalPort 4000-4099 -Action Allow"
Write-Host "  4. Install and start the Windows service 'Kriel' (elevated PowerShell):"
Write-Host "       & '$exeDest' service install"
Write-Host "     service install registers an auto-start service named 'Kriel' (display name"
Write-Host "     'Kriel PaaS') and requests a start. Check it with: Get-Service Kriel"
Write-Host "     Stop it with: Stop-Service Kriel"
Write-Host "     Remove it with: & '$exeDest' service uninstall"
Write-Host "     'kriel.exe service run' is the entry point used by the Windows Service"
Write-Host "     Control Manager; run it only when debugging the service."
Write-Host "     The service reads its config from $envDest (next to kriel.exe), runs as"
Write-Host "     LocalSystem, and writes backend logs to $env:ProgramData\Kriel\logs\kriel.log."
Write-Host "  5. Print version/help with: & '$exeDest' version | help"
