# -*- coding: utf-8 -*-
"""整理本轮修复交付：二进制、源码快照、差异与有证据的状态报告。"""
from pathlib import Path
import argparse
import csv
import difflib
import hashlib
import json
import shutil
import subprocess

# 可调路径集中配置；不读取、打包或输出用户的 API Key 配置文件。
REPO = Path(__file__).resolve().parents[2]
DEFAULT_ROOT = Path(r'C:\Users\liuss\QFluxCases\AgentRepair20261121')
AUDIT = Path(r'C:\Users\liuss\Documents\ChatGPT\AI智能体开发\CFD-Agent-Audit-20261121')
REPORT_DIR = Path(r'C:\Users\liuss\Documents\ChatGPT\AI智能体开发\CFD-Agent-Repair-20261121')
EXE_NAME = 'Agent-repaired-20261121.exe'
SOURCE_DIRS = ['src', 'assets', 'validation']
SOURCE_FILES = ['Cargo.toml', 'Cargo.lock', 'README.md']


def digest(path):
    result = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            result.update(block)
    return result.hexdigest()


def save_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2), encoding='utf-8')


def main(root):
    if 'version = "0.1.7"' not in (REPO / 'Cargo.toml').read_text(encoding='utf-8').split('[dependencies]')[0]:
        raise ValueError('当前源码已不是 v0.1.7，禁止用旧交付脚本重新命名新版本二进制。请使用对应版本的交付流程。')
    verification = json.loads((root / 'verification.json').read_text(encoding='utf-8'))
    assert verification['status'] == 'passed'
    assert '100 passed; 0 failed; 2 ignored' in (root / 'evidence/regression-final.log').read_text(encoding='utf-8')
    assert 'Finished `release`' in (root / 'evidence/build-release.log').read_text(encoding='utf-8')
    binary = REPO / 'target/release/qflux-agent.exe'
    output = REPO / 'dist' / EXE_NAME
    output.parent.mkdir(exist_ok=True)
    shutil.copy2(binary, output)
    assert digest(output) == digest(binary)
    # 仅保存源码与验证脚本；不包含 target、案例大场文件或个人配置。
    files = [REPO / name for name in SOURCE_FILES]
    for name in SOURCE_DIRS:
        files.extend(file for file in (REPO / name).rglob('*')
                     if file.is_file() and '__pycache__' not in file.parts and file.suffix != '.pyc')
    snapshot = root / 'source-after'
    hashes = {}
    for file in sorted(files):
        relative = file.relative_to(REPO)
        target = snapshot / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(file, target)
        hashes[relative.as_posix()] = digest(file)
    save_json(root / 'source-after-sha256.json', hashes)
    # 与本轮修复前冻结快照对比；不把 HEAD 上已有的界面修改冒充本轮修改。
    before = AUDIT / 'source-snapshot'
    old_files = {file.relative_to(before).as_posix(): file for file in before.rglob('*') if file.is_file()}
    patch, changed = [], []
    for name in sorted(set(old_files) | set(hashes)):
        old = old_files.get(name)
        new = snapshot / name
        old_bytes = old.read_bytes() if old else b''
        new_bytes = new.read_bytes() if new.is_file() else b''
        if old_bytes == new_bytes:
            continue
        changed.append(name)
        try:
            old_lines = old_bytes.decode('utf-8').splitlines(keepends=True)
            new_lines = new_bytes.decode('utf-8').splitlines(keepends=True)
            patch.extend(difflib.unified_diff(old_lines, new_lines,
                fromfile='a/' + name if old else '/dev/null',
                tofile='b/' + name if new.is_file() else '/dev/null'))
        except UnicodeDecodeError:
            patch.append(f'Binary files differ: {name}\n')
    (root / 'repair-vs-audit.patch').write_text(''.join(patch), encoding='utf-8')
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=REPO, text=True).strip()
    status = subprocess.check_output(['git', 'status', '--short'], cwd=REPO, text=True, encoding='utf-8')
    (root / 'git-status.txt').write_text(status, encoding='utf-8')
    metadata = dict(version='0.1.7', source=str(REPO), head=head, committed=False,
                    binary=str(output), binary_bytes=output.stat().st_size,
                    binary_sha256=digest(output), changed_vs_audit=changed,
                    source_snapshot=str(snapshot), verification=str(root / 'verification.json'))
    save_json(root / 'delivery.json', metadata)
    # 保留原缺陷分类和复现步骤，另附本轮修复状态。
    statuses = {
        'A01': ('已修复', 'R_E_exit;R_tool_corrupt_field', '失败退出和校验失败向 ToolOut、步骤与阶段一致传播'),
        'A02': ('已修复', 'R_M_empty;R_mesh_2d', '独立 Gmsh 回读维度、非零单元、质量、尺寸和命名'),
        'A03': ('已修复', 'R_G_stale;R_G_corrupt', '本次产物快照与 FreeCAD 独立读取联合验收'),
        'A04': ('已修复', 'R_E_spawn', '启动失败结束 Running 步骤并标 Failed'),
        'A05': ('已修复', 'R_V_residual_only;R_field_truncated;R_tool_corrupt_field', '隔离输入与 CASE，匹配迭代，官方 API 回读完整末场'),
        'A06': ('已修复', 'R_V_negative_residual;unit tests', '拒绝负值、NaN/Inf 和异常残差'),
        'A07': ('已修复', 'R_timeout_closed', '管道关闭后继续轮询截止时间并结束进程树'),
        'A08': ('已修复', 'R_archive;R_repeat_recombine;verification.json', '独立运行目录、版本归档、来源散列及当前版本索引'),
        'A09': ('部分改善，仍需审阅', 'observations-ai-after.jsonl;observations-ai-format-correction.jsonl', '提示词约束归因和格式，仍存在把场回读宽泛归到后处理的措辞'),
        'B01': ('已修复', 'R_P_cores;R_P_args', '调用前校验类型、范围，防止静默丢弃参数和部分配置更新'),
        'B02': ('已修复', 'R_P_unknown', '拒绝未知字段，尺寸应写入 .geo 或受支持模板'),
        'B03': ('测试输入已纠正', '原审计 M05;本轮 R_M_fine', '面选择容差问题，不修改 Gmsh 算法'),
        'B04': ('隔离适配器已纠正', 'R_CGNS_fine;R_CGNS_serial', '使用实际导出标准 API 的 vtkcgns 库，未改厂商 DLL'),
        'B05': ('隔离适配器已纠正', 'R_C_setup-basic_fine;R_C_inspect_fine', '匹配已安装 qfxPyApi，未修改全局技能包'),
        'B06': ('已增加双重判据并更正原审计说明', 'R_final_fine;R_env_recombine;ERRATA', '统一 1e-5 与 QFX 逐方程门槛分别核验'),
        'C01': ('Agent 已规避本样本', 'R_unicode_geometry;R_unicode_mesh', '工作目录加相对文件名；非所有字符、路径和 Gmsh 版本保证'),
        'C02': ('已增加防误判门槛', 'R_G_stale;R_G_corrupt', '不把 FreeCAD 退出 0 当成产物有效；底层退出码行为未修改'),
        'C03': ('原生 API 异常待厂商确认', '原审计 C03/C04', '未修复或扩大为所有命名均不可用'),
        'C04': ('底层命名约定仍存在', '原审计 M10', 'CGNS 往返名称变为 section 名，需映射核验'),
        'C05': ('外部 reader 兼容待验', '原审计 X02/H03/H04', 'CGNS/HDF5 扩展名不保证 CFD-Post/EnSight 客户端可读'),
        'C06': ('底层能力范围', '原审计 M11/M12', '没有把 NGON/NFACE 编码往返当成 Gmsh 原生任意多面体生成'),
    }
    with (AUDIT / 'BUGS.csv').open(encoding='utf-8-sig', newline='') as stream:
        rows = list(csv.DictReader(stream))
    for row in rows:
        state, evidence, detail = statuses[row['id']]
        row.update(repair_status=state, repair_evidence=evidence, repair_detail=detail)
    rows.append(dict(id='A10', category='Agent 调度/解析', priority='P1', title='Windows 环境脚本路径转义失败',
                     owner='Agent 环境脚本适配器', scope='本轮新增发现',
                     reproduce='配置带空格的 qflux.env_script .bat 路径，执行 qflux_run 或官方场校验。',
                     expected='加载同一环境后运行求解器和场读取器。',
                     actual='修复前测试提示带反斜杠引号的 .bat 不是内部或外部命令。',
                     evidence='field_checker_uses_configured_runtime_environment 修复前失败日志',
                     repair_status='已修复', repair_evidence='R_env_preprocess;R_env_solve;R_env_recombine;unit test',
                     repair_detail='cmd 使用独立 raw 参数，结果校验共用环境脚本；Windows 实跑通过'))
    with (root / 'BUG-REPAIR-STATUS.csv').open('w', encoding='utf-8-sig', newline='') as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    # 汇总不同运行的量化结果；压力和场变量可追溯至相应独立回读报告。
    table = []
    for run in sorted(verification['runs'], key=lambda item: item['directory']):
        cells = sum(zone['cells'] for zone in run['field']['zones'])
        table.append(f"| {run['case']} | {Path(run['directory']).name} | {cells} | {run['iteration']} | {run['max_residual']:.7g} | {run['mass_imbalance_percent']:.7g}% |")
    bug_table = '\n'.join(f"| {row['id']} | {row['title']} | {row['repair_status']} |" for row in rows)
    report = f'''# Agent v0.1.7 修复与复验报告

**结论：已修复原审计 A01–A08、B01–B02 的执行缺陷，并补充 B06 的工程实际残差门槛读取；另修复本轮发现的 Windows 环境脚本转义问题 A10。AI 回答质量 A09 仅部分改善。**

日期：2026-11-21。验证平台：本机 Windows；没有实跑 Linux。Agent 仅调度外部程序、传参和解析/核验结果，未实现几何、网格、CFD 或内置后处理算法。

## 1. 交付位置与代码状态

- 修复可执行文件：`{output}`
- 版本：v0.1.7；大小：{output.stat().st_size:,} 字节。
- SHA256：`{digest(output)}`
- 直接修改原源码目录：`{REPO}`，不是 Documents 报告目录。HEAD：`{head}`；**尚未提交 Git**，保留此前已有修改。
- 修复前快照：`{before}`；修复后快照：[source-after](source-after)；只比较这两个快照的补丁：[repair-vs-audit.patch](repair-vs-audit.patch)。相对 Git HEAD 的全部差异还包含此前交互优化，不能全算本轮改动。
- [逐项缺陷状态和复现步骤](BUG-REPAIR-STATUS.csv)、[交付散列](delivery.json)、[自动证据核验](verification.json)。没有覆盖旧版本 EXE。

## 2. 逐项修复状态

| 编号 | 问题 | 本轮状态 |
|---|---|---|
{bug_table}

CSV 保留原审计的复现步骤，并增加修复证据 ID。证据 ID 对应 `evidence/<ID>.log` 和相应 `observations-*.jsonl`。C03–C06 沿用原审计证据，没有冒充本轮重新完成厂商修复或客户端验证。

## 3. 真实工具复验

真实依赖：FreeCAD 1.1.1、Gmsh CLI 4.15.0（Python 读取器 4.15.2）、已安装 TF-QFLUX Core、Microsoft MPI、匹配 qfxPyApi 的外部 Python 3.8.10。qcore PE 版本信息不足以唯一标识发行版，未据此编造版本号。

基准物理：120 × 10 × 10 mm 矩形直管，25°C 常物性水，ρ=997 kg/m³，μ=0.00089 Pa·s，入口 0.01 m/s，出口表压 0 Pa，稳态层流，能量方程关闭，FirstUpwind。Re≈112.02。两套四面体网格：1114、4321 体单元；没有棱柱层，也没有网格无关性证明。

| 案例 | 独立运行 ID | 体单元 | 最后迭代 | 最大残差 | 质量不平衡 |
|---|---|---:|---:|---:|---:|
{chr(10).join(table)}

统一基准为所有方程 ≤1e-5。独立 QFX 回读确认：实际原生 continuity 门槛为 1e-4，U.x/U.y/U.z 为 1e-5，必须与统一基准分开描述；原报告 B06 的设置描述更正见 [ERRATA](../AgentAudit20261121/ERRATA-20261121.md)（报告目录外的原审计更正文件）。修复代码同时检查 Agent 阈值和工程有效的逐方程门槛。本轮使用更严格的统一 1e-5，没有放宽标准。

质量不平衡定义为 `abs(m_in + m_out)/abs(m_in) × 100%`，采用同一第 65 次迭代的有符号质量流量，门槛 0.1%。这些数据由离线复核脚本整理；产品中的“求解验收通过”仍明确提示守恒和物理精度需另行验收。

实际末场经官方 API 打开，并导出 VTK XML，由外部脚本检查真实网格区、单元数、pressure / velocitymagnitude 的数量和有限值。当前 fine 场：4321 单元，p≈[-0.000120,0.487443] Pa，|U|≈[0.001706,0.014054] m/s。满足残差和质量平衡不等于压降或速度已获实验验证。

中文案例目录下 FreeCAD 建模、Gmsh 三维划分通过；显式 `dimension=2` 的二维网格通过；重复前处理/求解生成不同目录，历史结果和 QFX 哈希保持。带空格的许可证环境 `.bat` 路径完成真实串行前处理、求解、场回读及归档复验。许可证拒绝本身、任意特殊字符路径和超大规模资源耗尽没有在本轮制造实测。

## 4. 失败场景与归档核验

自动复核 {verification['observation_count']} 条确定性观察：{verification['successful_tool_steps']} 个正常工具步骤、9 个工具调用被正确拒绝、3 个异常场读取被拒绝，另有缺场/负残差、超时、归档和有效场读取探针。此计数混合正常与预期失败，不当作通过率。

- 外部退出码 17、启动路径不存在：ToolOut=false、步骤 Err、阶段 Failed；原始错误保留。
- 旧 STEP、文本伪装 STEP、零体网格：不标完成。STL 仅声明表面几何，不把无体表面当成已提取流体域。
- 仅残差没有末场、负残差、文本伪装 DAT、真实二进制 DAT 截断一半、缺少 SDK：拒绝完成验收和归档；截断二进制由 qFlux 原生 `ICmdLoadData` 明确拒绝，Agent 捕获后未崩溃。
- 提前关闭 stdout/stderr 后的 500 ms 超时探针约 1.27 s 返回 timed_out=true，包含系统终止进程开销，不是硬实时 500 ms 保证。
- 负核数、非字符串 args、不存在的 size_m 字段：执行前明确拒绝，不静默忽略。
- 每轮复制 QFX，记录源输入及 `.memory` 的 SHA256；输入改变、未完成本轮前处理时不能使用上轮 CASE。只在同一轮 data 目录匹配残差迭代与非初始化末场。
- 归档按 `04_results/runs/<ID>` 保存，生成 manifest 和 latest.json，复制后核对散列。离线复核全部真实归档及保留的历史运行，未将旧同名文件当作当前交付。

## 5. AI 及外部能力边界

修复后共发送 6 条合成 AI 提示，模型工具调用没有执行。单位换算正确；错误归因已改为区分参数来源、版本、底层工具，且提示失败可能残留部分文件。补充提示后，CGNS 的 NGON/NFACE 与 MSH 4.1 的区别回答正确，HDF5 兼容表述增加 reader/schema 限定。

剩余 A09：最后一个单位样本仍把结果校验和绘图宽泛归为后处理。该措辞不改变生产代码对校验环节的确定性分工，但不能保证 AI 对任意输入都不误读、不错荐；复杂参数和建议仍须依据实际工具返回审阅。不能用 6 条样本宣称通用自然语言验收完成。

本轮新增两套层流直管回归，没有新增完成湍流、CHT、传热辐射或瞬态工程的完整求解；原审计中配置回读不冒充这些物理的计算验证。声学按要求跳过。Gmsh 任意多面体生成、QFlux 原生改名异常、CGNS 名称往返和 CFD-Post/EnSight reader 兼容属于原审计中已说明的外部边界，未修改厂商实现。

**Windows 原生窗口视觉验收、CFD-Post 和 EnSight 实际桌面客户端读取仍未完成。** 本轮 100 个自动测试包含无窗口 egui 回归，不能代替原生窗口视觉确认；此前窗口控制服务超时的问题没有在本轮声称修好。原生 CGNS/HDF5 和 EnSight 文件的既有独立 reader 测试详见原审计。

## 6. 使用与复现

本机已在 `%APPDATA%/QFluxAgent/config.json` 填写新增的 `qflux.check_exe`，指向 `D:/CFD_Tools/qflux_py38/python.exe`；修改前备份保留在同一私有配置目录。其他设置未改，配置与 API Key 不在交付快照中。新建测试计划只使用内存配置副本，不替换实际用户案例。

其他机器须安装自己的 FreeCAD、Gmsh、QFlux；默认网格校验 Python 要能 `import gmsh`，末场校验 Python 要匹配 qfxPyApi ABI 和许可证环境。设置页已提供外部校验运行时和模板入口。内置外部校验超时为 2 分钟，超大工程需另外验证；当前 DAT 二进制预检仅按本机版本验证，未保证所有历史版本。Rust 新依赖 sha2 0.10.9 已锁定。

```powershell
# 在上述源码目录运行，常规回归不启动真实软件。
cargo test --locked
cargo build --release --locked
# 复核已保存的真实证据，不重跑或覆盖案例。
python validation/repair/verify.py --root "{root}"
```

真实工具测试需另准备全新隔离目录：`prepare.py` 先产生计划，再设置 `QFLUX_AUDIT_PLAN`，显式执行 `cargo test --locked acceptance_full_chain -- --ignored --nocapture`；正常 cargo test 默认忽略这类外部工具测试。`followup.py` 只能接在初始真实测试之后运行，不可对原案例目录无条件重跑。`deliver.py` 仅整理已有证据和二进制，不代替测试。

最终检查：100 passed / 0 failed / 2 ignored；release 编译成功；修复文件 rustfmt --check、Python AST、git diff --check 通过。源码采用 Windows/Linux 条件分支，但 Linux 运行未实测。
'''
    # 报告本身使用绝对链接到更正文件，避免跨报告目录的相对路径歧义。
    report = report.replace('../AgentAudit20261121/ERRATA-20261121.md',
                            (AUDIT / 'ERRATA-20261121.md').as_posix())
    (root / 'REPAIR-REPORT.md').write_text(report, encoding='utf-8')
    REPORT_DIR.mkdir(parents=True, exist_ok=True)
    for name in ['REPAIR-REPORT.md', 'BUG-REPAIR-STATUS.csv', 'delivery.json', 'verification.json',
                 'source-after-sha256.json', 'repair-vs-audit.patch', 'git-status.txt']:
        shutil.copy2(root / name, REPORT_DIR / name)
    # Documents 中的报告入口链接到证据原位置，源码快照仍在隔离修复目录。
    report = report.replace('(source-after)', f'({snapshot.as_posix()})')
    (REPORT_DIR / 'REPAIR-REPORT.md').write_text(report, encoding='utf-8')
    print(json.dumps(metadata, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=DEFAULT_ROOT)
    try:
        main(parser.parse_args().root)
    except (OSError, ValueError, AssertionError, subprocess.CalledProcessError) as error:
        raise SystemExit(f'交付整理失败：{error}') from error
