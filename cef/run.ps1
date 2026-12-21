[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$NoBuild,
    [string]$BackendUrl,
    [string]$BackendToken,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$ExtraArgs
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$CefVersion = "158.0.7"
$CefPlatformDir = "cef_windows_x86_64"

# 1. Prepend VS 2022 BuildTools CMake & Ninja + CEF runtime path
$VsCmakeBase = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake"
foreach ($toolDir in @((Join-Path $VsCmakeBase "Ninja"), (Join-Path $VsCmakeBase "CMake\bin"))) {
    if ((Test-Path $toolDir) -and -not ($env:PATH -split ";" | Where-Object { $_ -ieq $toolDir })) {
        $env:PATH = "$toolDir;$env:PATH"
    }
}

if (-not $env:CEF_PATH) {
    $env:CEF_PATH = Join-Path $env:USERPROFILE ".cache\cef"
}

if ($env:CARGO_TARGET_DIR) {
    $TargetRoot = $env:CARGO_TARGET_DIR
} elseif ($ScriptDir.Length -gt 80) {
    $TargetRoot = Join-Path $env:USERPROFILE ".cache\dahow-cef-target"
    $env:CARGO_TARGET_DIR = $TargetRoot
} else {
    $TargetRoot = Join-Path $ScriptDir "target"
}

if (-not $NoBuild) {
    $buildScript = Join-Path $ScriptDir "build.ps1"
    if ($Release) {
        & $buildScript -Release
    } else {
        & $buildScript
    }
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

$profile = if ($Release) { "release" } else { "debug" }
$TargetDir = Join-Path $TargetRoot $profile
$ExePath = Join-Path $TargetDir "dahow-cef.exe"

if (-not (Test-Path $ExePath)) {
    throw "dahow-cef.exe not found at $ExePath. Run .\build.ps1 first."
}

$ResolvedCefDir = Join-Path (Join-Path $env:CEF_PATH $CefVersion) $CefPlatformDir
if ((Test-Path $ResolvedCefDir) -and -not ($env:PATH -split ";" | Where-Object { $_ -ieq $ResolvedCefDir })) {
    $env:PATH = "$TargetDir;$ResolvedCefDir;$env:PATH"
} elseif (-not ($env:PATH -split ";" | Where-Object { $_ -ieq $TargetDir })) {
    $env:PATH = "$TargetDir;$env:PATH"
}

if ($BackendUrl) {
    $env:DAHOW_BACKEND_URL = $BackendUrl
}
if ($BackendToken) {
    $env:DAHOW_BACKEND_TOKEN = $BackendToken
}

Write-Host "[cef/run] Launching $ExePath" -ForegroundColor Green
if ($ExtraArgs -and $ExtraArgs.Count -gt 0) {
    & $ExePath @ExtraArgs
} else {
    & $ExePath
}
exit $LASTEXITCODE
