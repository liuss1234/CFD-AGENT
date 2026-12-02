# QFLUX Agent 测试入口
# 用法：.\scripts\test.ps1 [-Filter <pattern>] [-Parallel] [-Repeat <n>]
#
# 默认串行运行，确保依赖本地 TCP mock 的测试稳定通过。
# -Parallel 允许并发（更快，但在慢机器上可能偶发失败）。
# -Repeat N 重复 N 轮并发，用于稳定性验证（默认 1）。

param(
    [string]$Filter   = "",
    [switch]$Parallel = $false,
    [int]$Repeat      = 1
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot | Split-Path -Parent

# 确保 cargo 在 PATH 里
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $env:PATH += ";$env:USERPROFILE\.cargo\bin"
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "找不到 cargo，请先安装 Rust 工具链：https://rustup.rs"
    exit 1
}

Set-Location $root
Write-Host "工作目录：$root" -ForegroundColor Cyan
Write-Host "rustc：$(rustc --version)"   -ForegroundColor Cyan
Write-Host "cargo：$(cargo --version)"   -ForegroundColor Cyan

# 构建参数
$threads = if ($Parallel) { "" } else { "--test-threads=1" }
$filterArg = if ($Filter) { $Filter } else { "" }

$pass = 0; $fail = 0
for ($i = 1; $i -le $Repeat; $i++) {
    if ($Repeat -gt 1) { Write-Host "`n--- 轮次 $i/$Repeat ---" -ForegroundColor Yellow }

    $log = "$env:TEMP\qflux-test-run-$i.log"
    $args = @("test")
    if ($threads) { $args += "--"; $args += $threads }
    if ($filterArg) { $args += $filterArg }

    & cargo @args 2>&1 | Tee-Object -FilePath $log | Out-Null
    $code = $LASTEXITCODE

    $summary = (Select-String -Path $log -Pattern "test result:").Line
    Write-Host $summary -ForegroundColor $(if ($code -eq 0) { 'Green' } else { 'Red' })

    if ($code -eq 0) {
        $pass++
    } else {
        $fail++
        Write-Host "失败项：" -ForegroundColor Red
        Select-String -Path $log -Pattern "FAILED$" | ForEach-Object { Write-Host "  $($_.Line)" -ForegroundColor Red }
        if ($Repeat -eq 1) { exit 1 }
    }
}

if ($Repeat -gt 1) {
    Write-Host "`n稳定性：$pass/$Repeat 轮通过，$fail 轮失败" -ForegroundColor $(if ($fail -eq 0) { 'Green' } else { 'Yellow' })
    if ($fail -gt 0) { exit 1 }
}
