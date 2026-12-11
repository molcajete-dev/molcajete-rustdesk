#Requires -Version 5.1
<#
.SYNOPSIS
    Starts molcajete-rustdesk on Windows as an external protocol plugin for molcajete-gateway.
#>
[CmdletBinding()]
param(
    [string]$Listen = "127.0.0.1:4834",
    [string]$SharedSecretFile = "",
    [string]$LogLevel = "info"
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$exeCandidates = @(
    (Join-Path $scriptDir "molcajete-rustdesk.exe"),
    (Join-Path (Get-Location) "molcajete-rustdesk.exe")
)
$exe = $exeCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $exe) {
    $cmd = Get-Command molcajete-rustdesk.exe -ErrorAction SilentlyContinue
    if ($cmd) { $exe = $cmd.Source }
}
if (-not $exe) {
    throw "molcajete-rustdesk.exe was not found in the current directory or PATH."
}

$resolvedSecret = $null
if ($SharedSecretFile) {
    $resolvedSecret = $SharedSecretFile
} elseif ($env:MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE) {
    $resolvedSecret = $env:MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE
} elseif (-not $env:MOLCAJETE_RUSTDESK_SHARED_SECRET) {
    $secretCandidates = @(
        (Join-Path $scriptDir "config\rustdesk.key"),
        (Join-Path $scriptDir "rustdesk.key")
    )
    if ($env:ProgramData) {
        $secretCandidates += (Join-Path $env:ProgramData "molcajete\rustdesk.key")
    }
    $resolvedSecret = $secretCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}

if ($PSBoundParameters.ContainsKey("Listen")) {
    $env:MOLCAJETE_RUSTDESK_LISTEN = $Listen
} elseif (-not $env:MOLCAJETE_RUSTDESK_LISTEN) {
    $env:MOLCAJETE_RUSTDESK_LISTEN = $Listen
}

$toml = Join-Path (Get-Location) "rustdesk.toml"
$tomlHasSecret = (Test-Path $toml) -and (Select-String -Path $toml -Pattern '^\s*shared_secret' -Quiet)

if (-not $resolvedSecret -and -not $env:MOLCAJETE_RUSTDESK_SHARED_SECRET -and -not $tomlHasSecret) {
    $configDir = Join-Path $scriptDir "config"
    if (-not (Test-Path $configDir)) {
        New-Item -ItemType Directory -Path $configDir | Out-Null
    }
    $resolvedSecret = Join-Path $configDir "rustdesk.key"
    $bytes = New-Object byte[] 32
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    $rng.GetBytes($bytes)
    $rng.Dispose()
    $secret = -join ($bytes | ForEach-Object { $_.ToString("x2") })
    Set-Content -Path $resolvedSecret -Value $secret -Encoding ASCII
    Write-Host "Generated a shared secret in $resolvedSecret. Give molcajete-gateway the same secret ([[plugins]] shared_secret_file)."
}

if ($resolvedSecret) {
    $env:MOLCAJETE_RUSTDESK_SHARED_SECRET_FILE = $resolvedSecret
}

if ($PSBoundParameters.ContainsKey("LogLevel")) {
    $env:MOLCAJETE_RUSTDESK_LOG_LEVEL = $LogLevel
} elseif (-not $env:MOLCAJETE_RUSTDESK_LOG_LEVEL) {
    $env:MOLCAJETE_RUSTDESK_LOG_LEVEL = $LogLevel
}

Write-Host "Starting molcajete-rustdesk on $($env:MOLCAJETE_RUSTDESK_LISTEN)..."
& $exe
