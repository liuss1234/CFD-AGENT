#requires -Version 5.1
<#
.SYNOPSIS
    CFD-AGENT 真实环境自检（Windows 本机）。

.DESCRIPTION
    只读探测 FreeCAD/FreeCADGui/PySide、Gmsh、QFLUX(qfxPyApi)、mpiexec 与许可证线索，
    可选调用仓库自带的 probe_environment.py 和七叶风扇真实链路冒烟。
    不安装软件、不修改应用配置；只有显式 -RunFanSmoke 才会创建案例目录。

    输出：每个检查项的 PASS / FAIL / SKIP / BLOCKED 明细，以及
          validation\windows\out\real-env-<时间>.json 证据文件。
    退出码：0 = 无 FAIL；1 = 存在 FAIL。

.PARAMETER RepoRoot
    仓库根目录，默认由脚本位置向上两级推断。

.PARAMETER Profile
    环境 JSON（可由 assets\skills\freecad-gmsh-qflux\assets\environment.example.json 复制填写）。
    不传时优先使用环境目录中的 environment.local.json，否则自动生成到 out\ 下。

.PARAMETER AgentExe
    qflux-agent.exe 路径，默认查找 target\release、target\debug 与 dist。

.PARAMETER OutDir
    证据输出目录，默认 validation\windows\out。

.PARAMETER RunFanSmoke
    运行七叶风扇示例的真实几何/网格/QFLUX 导入冒烟（会新建目录并调用外部软件）。

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File validation\windows\real-env-check.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File validation\windows\real-env-check.ps1 `
        -Profile C:\Temp\environment.local.json -RunFanSmoke
#>
[CmdletBinding()]
param(
    [string]$RepoRoot,
    [string]$Profile,
    [string]$AgentExe,
    [string]$OutDir,
    [switch]$RunFanSmoke
)

$ErrorActionPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'

if (-not $RepoRoot) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
}
if (-not $OutDir) {
    $OutDir = Join-Path $PSScriptRoot 'out'
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'

$results = New-Object System.Collections.Generic.List[object]

function Add-Result {
    param([string]$Item, [string]$Status, [string]$Detail)
    $script:results.Add([pscustomobject]@{ item = $Item; status = $Status; detail = $Detail })
    Write-Host ('[{0,-7}] {1,-28} {2}' -f $Status, $Item, $Detail)
}

function First-Existing {
    param([string[]]$Paths)
    foreach ($path in $Paths) {
        if ($path -and (Test-Path -LiteralPath $path)) {
            return (Resolve-Path -LiteralPath $path).Path
        }
    }
    return $null
}

function Find-Glob {
    param([string]$Root, [string]$Pattern)
    if (-not $Root -or -not (Test-Path -LiteralPath $Root)) { return @() }
    return @(Get-ChildItem -Path (Join-Path $Root $Pattern) -ErrorAction SilentlyContinue |
        ForEach-Object { $_.FullName })
}

function Invoke-Capture {
    param([string]$Exe, [string[]]$ArgList)
    $output = & $Exe @ArgList 2>&1 | Out-String
    return [pscustomobject]@{ code = $LASTEXITCODE; output = $output.Trim() }
}

Write-Host ''
Write-Host '=== CFD-AGENT 真实环境自检 ===' -ForegroundColor Cyan
$os = Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue
$osText = if ($os) { "$($os.Caption) $($os.Version) ($env:PROCESSOR_ARCHITECTURE)" } else { "$env:OS $([Environment]::OSVersion.VersionString)" }
Add-Result '操作系统' 'INFO' $osText

# ---------------------------------------------------------------- 可执行文件
$freecadCandidates = @()
$gmshCandidates = @()
$qfluxCandidates = @()
$mpiCandidates = @()
$roots = @($env:ProgramFiles, ${env:ProgramFiles(x86)}, 'D:\Program Files', 'C:\Program Files') | Where-Object { $_ }
foreach ($root in $roots) {
    $freecadCandidates += Find-Glob $root 'FreeCAD*\bin\FreeCADCmd.exe'
    $gmshCandidates += Find-Glob $root 'gmsh*\gmsh.exe'
    $qfluxCandidates += Find-Glob $root '*QFLUX*'
    $qfluxCandidates += Find-Glob $root 'TenFong\QFLUX'
    $mpiCandidates += Find-Glob $root 'Microsoft MPI\Bin\mpiexec.exe'
}
$freecadCmd = First-Existing $freecadCandidates
if (-not $freecadCmd) { $freecadCmd = (Get-Command FreeCADCmd.exe -ErrorAction SilentlyContinue).Source }
$freecadGui = $null
if ($freecadCmd) { $freecadGui = First-Existing @((Join-Path (Split-Path $freecadCmd -Parent) 'FreeCAD.exe')) }
if (-not $gmshCandidates -and $freecadCmd) { $gmshCandidates += (Join-Path (Split-Path $freecadCmd -Parent) 'gmsh.exe') }
$gmshExe = First-Existing $gmshCandidates
if (-not $gmshExe) { $gmshExe = (Get-Command gmsh.exe -ErrorAction SilentlyContinue).Source }
if (-not $qfluxCandidates -and $env:QFLUX_HOME) { $qfluxCandidates += $env:QFLUX_HOME }
$qfluxDir = First-Existing $qfluxCandidates
$mpiexec = First-Existing $mpiCandidates
if (-not $mpiexec) { $mpiexec = (Get-Command mpiexec.exe -ErrorAction SilentlyContinue).Source }

if ($freecadCmd) {
    $r = Invoke-Capture $freecadCmd @('--version')
    $detail = if ($r.output) { ($r.output -split "`r?`n")[0] } else { '已找到可执行文件（--version 无输出）' }
    Add-Result 'FreeCADCmd' 'PASS' "$freecadCmd | $detail"
} else {
    Add-Result 'FreeCADCmd' 'FAIL' '未找到 FreeCADCmd.exe；请安装 FreeCAD 或把 bin 目录加入 PATH'
}
if ($freecadGui) { Add-Result 'FreeCAD GUI' 'PASS' $freecadGui } else { Add-Result 'FreeCAD GUI' 'SKIP' '仅缺 GUI（命令行验收可不要求）' }

if ($gmshExe) {
    $r = Invoke-Capture $gmshExe @('--version')
    $detail = if ($r.output) { ($r.output -split "`r?`n")[0] } else { '已找到可执行文件' }
    Add-Result 'Gmsh' 'PASS' "$gmshExe | $detail"
} else {
    Add-Result 'Gmsh' 'FAIL' '未找到 gmsh.exe；请安装 Gmsh 或配置 PATH'
}

if ($qfluxDir) { Add-Result 'QFLUX 安装目录' 'PASS' $qfluxDir } else { Add-Result 'QFLUX 安装目录' 'FAIL' '未找到 QFLUX 目录；可设置 QFLUX_HOME' }
if ($mpiexec) {
    $r = Invoke-Capture $mpiexec @('-version')
    $detail = if ($r.output) { ($r.output -split "`r?`n")[0] } else { '已找到可执行文件' }
    Add-Result 'mpiexec' 'PASS' "$mpiexec | $detail"
} else {
    Add-Result 'mpiexec' 'FAIL' '未找到 mpiexec.exe；请安装 Microsoft MPI'
}

$agentCandidates = @()
if ($AgentExe) { $agentCandidates += $AgentExe }
$agentCandidates += (Join-Path $RepoRoot 'target\release\qflux-agent.exe')
$agentCandidates += (Join-Path $RepoRoot 'target\debug\qflux-agent.exe')
$agentCandidates += Find-Glob (Join-Path $RepoRoot 'dist') '*.exe'
$agent = First-Existing $agentCandidates
if ($agent) {
    $r = Invoke-Capture $agent @('--version')
    Add-Result 'qflux-agent' 'PASS' "$agent | $($r.output)"
    $c = Invoke-Capture $agent @('--check-config')
    if ($c.code -eq 0 -and $c.output) {
        Add-Result 'Agent 配置读取' 'PASS' ($c.output -replace "`r?`n", ' ')
    } else {
        Add-Result 'Agent 配置读取' 'FAIL' "退出码 $($c.code)：$($c.output)"
    }
} else {
    Add-Result 'qflux-agent' 'SKIP' '未找到已构建的 qflux-agent.exe（可先 cargo build --release --locked）'
}

# ---------------------------------------------------------------- Python 环境
$python = (Get-Command python.exe -ErrorAction SilentlyContinue).Source
$pythonArgs = @()
if (-not $python) {
    $pyLauncher = (Get-Command py.exe -ErrorAction SilentlyContinue).Source
    if ($pyLauncher) {
        $python = $pyLauncher
        $pythonArgs = @('-3')
    }
}
if ($python) {
    $r = Invoke-Capture $python ($pythonArgs + @('--version'))
    Add-Result 'Python（宿主）' 'PASS' "$python | $($r.output)"
} else {
    Add-Result 'Python（宿主）' 'FAIL' '未找到 python.exe / py.exe；自检脚本与 Gmsh API 需要 Python 3'
}

$exampleProfile = Join-Path $RepoRoot 'assets\skills\freecad-gmsh-qflux\assets\environment.example.json'
if (-not $Profile) {
    $localCandidate = Join-Path $RepoRoot 'assets\skills\freecad-gmsh-qflux\assets\environment.local.json'
    if (Test-Path -LiteralPath $localCandidate) {
        $Profile = $localCandidate
    }
}
$profileData = $null
if (-not $Profile -and (Test-Path -LiteralPath $exampleProfile)) {
    $template = Get-Content -LiteralPath $exampleProfile -Raw | ConvertFrom-Json
    if ($freecadGui) { $template.freecad_gui = $freecadGui }
    if ($freecadCmd) { $template.freecad_cmd = $freecadCmd }
    if ($gmshExe) { $template.gmsh_exe = $gmshExe }
    if ($qfluxDir) { $template.qflux_directory = $qfluxDir }
    if ($python) { $template.python_mesh = $python }
    $templateQfluxPython = @()
    if ($qfluxDir) { $templateQfluxPython += (Join-Path $qfluxDir 'python.exe') }
    $templateQfluxPython += 'D:\CFD_Tools\qflux_py38\python.exe'
    foreach ($candidate in $templateQfluxPython) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { $template.python_qflux = $candidate; break }
    }
    $Profile = Join-Path $OutDir 'environment.local.json'
    $template | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $Profile -Encoding UTF8
    Add-Result '环境配置模板' 'INFO' "已生成 $Profile；请补齐 gmsh_api / exchange_api / python_qflux 后重跑"
}
if ($Profile -and (Test-Path -LiteralPath $Profile)) {
    $profileData = Get-Content -LiteralPath $Profile -Raw | ConvertFrom-Json
} elseif ($Profile) {
    Add-Result '环境配置' 'FAIL' "配置不存在：$Profile"
} else {
    Add-Result '环境配置' 'SKIP' '未提供 -Profile，且无法从模板生成'
}

function Test-Python-Import {
    param([string]$Label, [string]$Exe, [string[]]$ExeArgs, [string]$Code)
    if (-not $Exe) { Add-Result $Label 'SKIP' '解释器未找到'; return }
    $r = Invoke-Capture $Exe ($ExeArgs + @('-c', $Code))
    if ($r.code -eq 0 -and $r.output) {
        Add-Result $Label 'PASS' (($r.output -split "`r?`n")[-1])
    } else {
        $first = if ($r.output) { ($r.output -split "`r?`n")[-1] } else { "退出码 $($r.code)" }
        Add-Result $Label 'FAIL' $first
    }
}

if ($freecadCmd) {
    Test-Python-Import 'FreeCAD 模块' $freecadCmd @() 'import FreeCAD, FreeCADGui; print("FreeCAD", ".".join(FreeCAD.Version()[:3]))'
    Test-Python-Import 'PySide（FreeCAD）' $freecadCmd @() 'import PySide2; print("PySide2", PySide2.__version__)'
    if ($results[$results.Count - 1].status -ne 'PASS') {
        Test-Python-Import 'PySide（FreeCAD）' $freecadCmd @() 'import PySide; print("PySide", PySide.__version__)'
    }
}

$pathParts = @()
if ($profileData -and $profileData.gmsh_api) { $pathParts += "r'$($profileData.gmsh_api)'" }
if ($profileData -and $profileData.exchange_api) { $pathParts += "r'$($profileData.exchange_api)'" }
$meshCode = 'import gmsh,numpy,h5py;print("gmsh",gmsh.__version__,"numpy",numpy.__version__,"h5py",h5py.__version__)'
if ($pathParts.Count -gt 0) {
    $meshCode = "import sys;sys.path[:0]=[" + ($pathParts -join ',') + '];' + $meshCode
}
Test-Python-Import 'Gmsh Python API' $python $pythonArgs $meshCode

$qfluxPython = $null
if ($profileData -and $profileData.python_qflux) { $qfluxPython = $profileData.python_qflux }
if (-not $qfluxPython -and $qfluxDir) {
    $qfluxPythonCandidates = @()
    if ($qfluxDir) { $qfluxPythonCandidates += (Join-Path $qfluxDir 'python.exe') }
    $qfluxPythonCandidates += 'D:\CFD_Tools\qflux_py38\python.exe'
    foreach ($candidate in $qfluxPythonCandidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { $qfluxPython = $candidate; break }
    }
}
if ($qfluxPython -and -not (Test-Path -LiteralPath $qfluxPython)) { $qfluxPython = $null }
if ($qfluxPython -and $qfluxDir) {
    $code = "import os,sys;d=r'$qfluxDir';sys.path.insert(0,d);os.add_dll_directory(d);import qfxPyApi;print('qfxPyApi',qfxPyApi.__file__)"
    Test-Python-Import 'qfxPyApi（QFLUX ABI）' $qfluxPython @() $code
} else {
    Add-Result 'qfxPyApi（QFLUX ABI）' 'SKIP' '未找到与 QFLUX 匹配的 python_qflux'
}

# ---------------------------------------------------------------- 许可证线索
$licenseEnv = @()
foreach ($name in @('QFLUX_LICENSE', 'LM_LICENSE_FILE', 'LSERVRC', 'QFLUX_HOME')) {
    foreach ($scope in @('Process', 'User', 'Machine')) {
        $value = [Environment]::GetEnvironmentVariable($name, $scope)
        if ($value) { $licenseEnv += "$name=$value"; break }
    }
}
$licenseStatus = 'SKIP'
$licenseDetail = '未设置（许可证可能由安装目录或服务端管理）'
if ($licenseEnv.Count -gt 0) {
    $licenseStatus = 'INFO'
    $licenseDetail = $licenseEnv -join '; '
}
Add-Result '许可证环境变量' $licenseStatus $licenseDetail
$licenseFiles = @()
if ($qfluxDir) {
    $licenseFiles = @(Get-ChildItem -Path $qfluxDir -Filter '*.lic' -Recurse -Depth 2 -ErrorAction SilentlyContinue |
        ForEach-Object { $_.FullName })
}
if ($licenseFiles) {
    Add-Result '许可证文件' 'INFO' ($licenseFiles -join '; ')
} else {
    Add-Result '许可证文件' 'SKIP' 'QFLUX 目录下未发现 *.lic'
}
Add-Result '许可证可用性' 'BLOCKED' '静态文件/环境变量不能证明可检出；需真实导入或求解一次，以日志中的 license 关键词为准'

# ---------------------------------------------------------------- 官方环境探针
$probe = Join-Path $RepoRoot 'assets\skills\freecad-gmsh-qflux\scripts\probe_environment.py'
if (-not $python) {
    Add-Result 'probe_environment.py' 'SKIP' '缺少 Python'
} elseif (-not $Profile -or -not $profileData) {
    Add-Result 'probe_environment.py' 'SKIP' '缺少环境配置 JSON'
} else {
    $missing = @()
    foreach ($key in @('freecad_gui', 'freecad_cmd', 'gmsh_exe', 'gmsh_api', 'exchange_api', 'python_mesh', 'python_qflux', 'qflux_directory')) {
        if (-not $profileData.$key) { $missing += $key }
    }
    if ($missing.Count -gt 0) {
        Add-Result 'probe_environment.py' 'SKIP' ('环境配置仍缺字段：' + ($missing -join ', '))
    } else {
        $probeOut = Join-Path $OutDir ("probe-env-" + $stamp + ".json")
        $r = Invoke-Capture $python ($pythonArgs + @($probe, '--profile', $Profile, '--check-imports', '--output', $probeOut))
        if ($r.code -eq 0) {
            Add-Result 'probe_environment.py' 'PASS' "报告 $probeOut"
        } else {
            Add-Result 'probe_environment.py' 'FAIL' (($r.output -split "`r?`n")[-1])
        }
    }
}

# ---------------------------------------------------------------- 真实链路冒烟
if ($RunFanSmoke) {
    $runner = Join-Path $RepoRoot 'assets\skills\freecad-gmsh-qflux\scripts\run_fan_example.py'
    if (-not (Test-Path -LiteralPath $runner)) {
        Add-Result '风扇真实链路冒烟' 'FAIL' "缺少脚本：$runner"
    } elseif (-not $python) {
        Add-Result '风扇真实链路冒烟' 'SKIP' '缺少 Python'
    } elseif (-not $Profile -or -not $profileData) {
        Add-Result '风扇真实链路冒烟' 'SKIP' '缺少环境配置 JSON'
    } else {
        $workspace = Join-Path $OutDir ("fan-smoke-" + $stamp)
        $r = Invoke-Capture $python ($pythonArgs + @($runner, 'all', '--workspace', $workspace, '--profile', $Profile))
        $pointer = Join-Path $workspace 'latest_qflux_project.json'
        if ($r.code -eq 0 -and (Test-Path -LiteralPath $pointer)) {
            Add-Result '风扇真实链路冒烟' 'PASS' "FreeCAD/Gmsh/QFLUX 导入完成：$workspace"
        } else {
            $tail = if ($r.output) { ($r.output -split "`r?`n")[-1] } else { "退出码 $($r.code)" }
            Add-Result '风扇真实链路冒烟' 'FAIL' "$tail（日志：$workspace）"
        }
    }
} else {
    Add-Result '风扇真实链路冒烟' 'SKIP' '未指定 -RunFanSmoke'
}

# ---------------------------------------------------------------- 汇总
$report = [pscustomobject]@{
    generated = (Get-Date).ToString('s')
    computer = $env:COMPUTERNAME
    repo = $RepoRoot
    profile = $Profile
    detected = [pscustomobject]@{
        freecad_cmd = $freecadCmd
        freecad_gui = $freecadGui
        gmsh_exe = $gmshExe
        qflux_directory = $qfluxDir
        mpiexec = $mpiexec
        python = $python
        python_qflux = $qfluxPython
        agent = $agent
    }
    results = $results
}
$reportPath = Join-Path $OutDir ("real-env-" + $stamp + ".json")
$report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $reportPath -Encoding UTF8

$fail = @($results | Where-Object { $_.status -eq 'FAIL' }).Count
$blocked = @($results | Where-Object { $_.status -eq 'BLOCKED' }).Count
$passed = @($results | Where-Object { $_.status -eq 'PASS' }).Count
Write-Host ''
Write-Host ("合计：PASS {0} / FAIL {1} / BLOCKED {2}" -f $passed, $fail, $blocked) -ForegroundColor Cyan
Write-Host "证据：$reportPath"
if ($fail -gt 0) {
    Write-Host '存在 FAIL：请先修复缺失项，再执行真实验收；不要用 mock 结果代替。' -ForegroundColor Yellow
    exit 1
}
Write-Host '未发现 FAIL。许可证与真实求解仍需按命令清单实际跑一轮后判定。' -ForegroundColor Green
exit 0
