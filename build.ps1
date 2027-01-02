#requires -Version 5.1
<#
简示 v2027.1.2 一键校验 / 测试 / 编译 / 打包脚本
用法：
  powershell -ExecutionPolicy Bypass -File .\build.ps1
  powershell -ExecutionPolicy Bypass -File .\build.ps1 -CheckOnly
  powershell -ExecutionPolicy Bypass -File .\build.ps1 -SkipTests -NoInstaller
#>
[CmdletBinding()]
param(
    [switch]$CheckOnly,
    [switch]$SkipTests,
    [switch]$NoInstaller,
    [switch]$NoZip
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $Root

function Fail([string]$Message) {
    Write-Host "[失败] $Message" -ForegroundColor Red
    exit 1
}

function Info([string]$Message) {
    Write-Host "[简示] $Message" -ForegroundColor Cyan
}

function Step([string]$Message) {
    Write-Host ""
    Write-Host "== $Message ==" -ForegroundColor White
}

function Read-RootText([string]$RelativePath) {
    $full = Join-Path $Root $RelativePath
    if (-not (Test-Path -LiteralPath $full)) { Fail "缺少文件：$RelativePath" }
    return Get-Content -LiteralPath $full -Raw -Encoding UTF8
}

function Find-Tool([string]$Name, [string[]]$Fallbacks) {
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmd) { return $cmd.Source }
    foreach ($candidate in $Fallbacks) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { return $candidate }
    }
    return $null
}

# ---------------- 1. 版本号与文件完整性检查 ----------------
Step '校验版本与必需文件'

$versionText = Read-RootText 'VERSION.txt'
$versionMatch = [regex]::Match($versionText, '(\d{4}\.\d+\.\d+)')
if (-not $versionMatch.Success) { Fail 'VERSION.txt 中找不到版本号（例如 2027.1.2）' }
$Version = $versionMatch.Groups[1].Value
Info "目标版本：$Version"

$versionChecks = @(
    @{ Path = 'rust_indicator\Cargo.toml';          Pattern = '(?m)^\s*version\s*=\s*"([^"]+)"' },
    @{ Path = 'installer.nsi';                      Pattern = '!define\s+APP_VERSION\s+"([^"]+)"' },
    @{ Path = 'rust_indicator\src\settings.rs';     Pattern = 'APP_VERSION\s*:\s*&\s*str\s*=\s*"([^"]+)"' }
)
foreach ($check in $versionChecks) {
    $text = Read-RootText $check.Path
    $match = [regex]::Match($text, $check.Pattern)
    if (-not $match.Success) { Fail "无法从 $($check.Path) 读取版本号" }
    if ($match.Groups[1].Value -ne $Version) {
        Fail "版本号不一致：$($check.Path) = $($match.Groups[1].Value)，VERSION.txt = $Version"
    }
}
$nsiText = Read-RootText 'installer.nsi'
$viMatch = [regex]::Match($nsiText, 'VIProductVersion\s+"([^"]+)"')
if (-not $viMatch.Success -or $viMatch.Groups[1].Value -ne "$Version.0") {
    Fail "installer.nsi 的 VIProductVersion 应为 $Version.0"
}
Info '版本号一致性检查通过（5 处）'

$requiredFiles = @(
    'VERSION.txt',
    'README.md',
    '编译指南.md',
    'LICENSE',
    'THIRD-PARTY-NOTICES.md',
    'installer.nsi',
    'installer-assets\header.bmp',
    'installer-assets\welcome.bmp',
    'rust_indicator\Cargo.toml',
    'rust_indicator\Cargo.lock',
    'rust_indicator\build.rs',
    'rust_indicator\assets\icon.ico',
    'rust_indicator\assets\app.manifest',
    'rust_indicator\assets\resource.rc',
    'rust_indicator\src\main.rs',
    'rust_indicator\src\config.rs',
    'rust_indicator\src\settings.rs',
    'rust_indicator\src\overlay.rs',
    'rust_indicator\src\shapes.rs',
    'rust_indicator\src\editable.rs',
    'rust_indicator\src\detector.rs',
    'rust_indicator\src\hooks.rs',
    'rust_indicator\src\runtime.rs',
    'rust_indicator\src\tray.rs',
    'rust_indicator\src\caret_detector.rs',
    'rust_indicator\src\ime_detector.rs',
    'rust_indicator\src\win_ctx.rs',
    'rust_indicator\src\dpi.rs',
    'rust_indicator\src\autostart.rs',
    'rust_indicator\src\logger.rs'
)
foreach ($file in $requiredFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $Root $file))) { Fail "缺少必需文件：$file" }
}
Info "必需文件检查通过（$($requiredFiles.Count) 项）"

if ($CheckOnly) {
    Info '仅检查模式，不执行构建。'
    exit 0
}

# ---------------- 2. 检查构建工具 ----------------
Step '检查构建工具'

$cargoFallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
$cargo = Find-Tool 'cargo' @($cargoFallback)
if (-not $cargo) { Fail '找不到 cargo。请安装 Rust stable（rustup），并在安装后重开终端。' }
Info "cargo: $cargo"

$makensis = $null
if (-not $NoInstaller) {
    $makensis = Find-Tool 'makensis' @(
        'C:\Program Files (x86)\NSIS\makensis.exe',
        'C:\Program Files\NSIS\makensis.exe',
        (Join-Path $env:LOCALAPPDATA 'Programs\NSIS\makensis.exe')
    )
    if (-not $makensis) { Fail '找不到 makensis。请安装 NSIS 3 并把 makensis.exe 加入 PATH，或加 -NoInstaller 只编译绿色版。' }
    Info "makensis: $makensis"
}

# ---------------- 3. Rust 测试与编译 ----------------
Step '测试并编译 Rust 主程序'

$crateDir = Join-Path $Root 'rust_indicator'
Push-Location -LiteralPath $crateDir
try {
    if (-not $SkipTests) {
        Info 'cargo test'
        & $cargo test
        if ($LASTEXITCODE -ne 0) { Fail 'cargo test 未通过' }
    } else {
        Info '已跳过 cargo test（-SkipTests）'
    }

    Info 'cargo build --release'
    & $cargo build --release
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build 未通过' }
} finally {
    Pop-Location
}

$targetDir = Join-Path $crateDir 'target'
if ($env:CARGO_TARGET_DIR) { $targetDir = $env:CARGO_TARGET_DIR }
$builtExe = Join-Path $targetDir 'release\jianshi.exe'
if (-not (Test-Path -LiteralPath $builtExe)) { Fail "未找到编译产物：$builtExe" }

# ---------------- 4. 组装绿色版 ----------------
Step '组装绿色版'
$distDir = Join-Path $Root 'dist'
$greenDir = Join-Path $distDir '绿色版'
$stageDir = Join-Path $distDir 'build'
New-Item -ItemType Directory -Path $greenDir -Force | Out-Null
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
Get-ChildItem -LiteralPath $greenDir -File -ErrorAction SilentlyContinue | Remove-Item -Force

try {
    Copy-Item -LiteralPath $builtExe -Destination (Join-Path $greenDir '简示.exe') -Force
    # NSIS 脚本使用与目标三元组无关的固定暂存位置
    Copy-Item -LiteralPath $builtExe -Destination (Join-Path $stageDir 'jianshi.exe') -Force
} catch {
    Fail "写入绿色版失败（是否简示正在运行？）：$($_.Exception.Message)"
}
Info "绿色版：$greenDir"

# ---------------- 5. 生成安装包 ----------------
if (-not $NoInstaller) {
    Step '生成 NSIS 安装包'
    & $makensis /INPUTCHARSET UTF8 /V2 (Join-Path $Root 'installer.nsi')
    if ($LASTEXITCODE -ne 0) { Fail 'makensis 编译安装包失败' }

    $builtInstaller = Join-Path $Root "简示_v${Version}_安装包.exe"
    if (-not (Test-Path -LiteralPath $builtInstaller)) { Fail "安装包未生成：$builtInstaller" }
    $installerPath = Join-Path $distDir "简示_v${Version}_安装包.exe"
    try {
        Move-Item -LiteralPath $builtInstaller -Destination $installerPath -Force
    } catch {
        Fail "移动安装包到 dist 失败：$($_.Exception.Message)"
    }
    Info "安装包：$installerPath"
}

# ---------------- 6. 绿色版压缩包 ----------------
if (-not $NoZip) {
    Step '压缩绿色版'
    $zipPath = Join-Path $distDir "简示_v${Version}_绿色版.zip"
    try {
        Compress-Archive -Path $greenDir -DestinationPath $zipPath -Force
    } catch {
        Fail "压缩绿色版失败：$($_.Exception.Message)"
    }
    Info "绿色版压缩包：$zipPath"
}

# ---------------- 7. 完成 ----------------
Step '完成'
Info "版本：$Version"
Info '源码包交付时请排除 dist、rust_indicator\target 与 *.log。'
