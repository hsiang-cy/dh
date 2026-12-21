[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$Clippy,
    [switch]$Test
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$CefVersion = "158.0.7"
$CefPlatformDir = "cef_windows_x86_64"

# 1. Prepend VS 2022 BuildTools CMake & Ninja to PATH (no extra install required)
$VsCmakeBase = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake"
$CmakeBin = Join-Path $VsCmakeBase "CMake\bin"
$NinjaBin = Join-Path $VsCmakeBase "Ninja"

foreach ($toolDir in @($NinjaBin, $CmakeBin)) {
    if (Test-Path $toolDir) {
        if (-not ($env:PATH -split ";" | Where-Object { $_ -ieq $toolDir })) {
            $env:PATH = "$toolDir;$env:PATH"
        }
    } else {
        Write-Warning "VS 2022 BuildTools directory not found: $toolDir"
    }
}

# 2. Configure shared CEF_PATH cache (reused across workspaces & cargo cleans)
if (-not $env:CEF_PATH) {
    $env:CEF_PATH = Join-Path $env:USERPROFILE ".cache\cef"
}
if (-not (Test-Path $env:CEF_PATH)) {
    New-Item -ItemType Directory -Path $env:CEF_PATH -Force | Out-Null
}

# 3. Guard against Windows MAX_PATH (260 chars) during CMake Ninja libcef_dll_wrapper compilation
#    when the repository is checked out under a deep directory (e.g., git worktrees or CI).
if ($env:CARGO_TARGET_DIR) {
    $TargetRoot = $env:CARGO_TARGET_DIR
} elseif ($ScriptDir.Length -gt 80) {
    $TargetRoot = Join-Path $env:USERPROFILE ".cache\dahow-cef-target"
    $env:CARGO_TARGET_DIR = $TargetRoot
    Write-Host "[cef/build] Deep workspace path ($($ScriptDir.Length) chars); using short CARGO_TARGET_DIR = $TargetRoot" -ForegroundColor Yellow
} else {
    $TargetRoot = Join-Path $ScriptDir "target"
}

Write-Host "[cef/build] CEF_PATH   = $env:CEF_PATH" -ForegroundColor Cyan
Write-Host "[cef/build] TARGET_DIR = $TargetRoot" -ForegroundColor Cyan
Write-Host "[cef/build] cmake      = $((Get-Command cmake -ErrorAction SilentlyContinue).Source)" -ForegroundColor Cyan
Write-Host "[cef/build] ninja      = $((Get-Command ninja -ErrorAction SilentlyContinue).Source)" -ForegroundColor Cyan

Push-Location $ScriptDir
try {
    if ($Clippy) {
        Write-Host "[cef/build] Running cargo clippy..." -ForegroundColor Cyan
        $clippyArgs = @("clippy", "--all-targets", "--", "-D", "warnings")
        if ($Release) { $clippyArgs = @("clippy", "--all-targets", "--release", "--", "-D", "warnings") }
        & cargo @clippyArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo clippy failed with exit code $LASTEXITCODE"
        }
    }

    if ($Test) {
        Write-Host "[cef/build] Running cargo test..." -ForegroundColor Cyan
        & cargo test
        if ($LASTEXITCODE -ne 0) {
            throw "cargo test failed with exit code $LASTEXITCODE"
        }
    }

    $buildArgs = @("build")
    $profile = "debug"
    if ($Release) {
        $buildArgs += "--release"
        $profile = "release"
    }

    Write-Host "[cef/build] Running cargo $($buildArgs -join ' ')..." -ForegroundColor Cyan
    & cargo @buildArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    # 4. Ensure CEF runtime DLLs, resources, locales, and DPI manifest sit beside dahow-cef.exe
    $TargetDir = Join-Path $TargetRoot $profile
    $ResolvedCefDir = Join-Path (Join-Path $env:CEF_PATH $CefVersion) $CefPlatformDir
    if (-not (Test-Path $ResolvedCefDir)) {
        $ResolvedCefDir = $env:CEF_PATH
    }

    if (Test-Path (Join-Path $ResolvedCefDir "libcef.dll")) {
        Write-Host "[cef/build] Syncing CEF runtime files from $ResolvedCefDir -> $TargetDir" -ForegroundColor Cyan
        $runtimeExtensions = @(".dll", ".pak", ".dat", ".bin", ".json")
        Get-ChildItem -Path $ResolvedCefDir -File | Where-Object {
            $runtimeExtensions -contains $_.Extension.ToLowerInvariant()
        } | ForEach-Object {
            $dest = Join-Path $TargetDir $_.Name
            if (-not (Test-Path $dest) -or ((Get-Item $dest).Length -ne $_.Length)) {
                Copy-Item -Path $_.FullName -Destination $dest -Force
            }
        }

        $srcLocales = Join-Path $ResolvedCefDir "locales"
        $dstLocales = Join-Path $TargetDir "locales"
        if (Test-Path $srcLocales) {
            if (-not (Test-Path $dstLocales)) {
                New-Item -ItemType Directory -Path $dstLocales -Force | Out-Null
            }
            Get-ChildItem -Path $srcLocales -File | ForEach-Object {
                $dest = Join-Path $dstLocales $_.Name
                if (-not (Test-Path $dest) -or ((Get-Item $dest).Length -ne $_.Length)) {
                    Copy-Item -Path $_.FullName -Destination $dest -Force
                }
            }
        }
    } else {
        Write-Warning "libcef.dll not found under $ResolvedCefDir (relying on cef-dll-sys build output)."
    }

    $manifestSrc = Join-Path $ScriptDir "resources\dahow-cef.exe.manifest"
    $manifestDst = Join-Path $TargetDir "dahow-cef.exe.manifest"
    if (Test-Path $manifestSrc) {
        Copy-Item -Path $manifestSrc -Destination $manifestDst -Force
    }

    $exePath = Join-Path $TargetDir "dahow-cef.exe"
    if (-not (Test-Path $exePath)) {
        throw "Expected executable not found at $exePath"
    }

    Write-Host "[cef/build] Build succeeded: $exePath" -ForegroundColor Green
} finally {
    Pop-Location
}
