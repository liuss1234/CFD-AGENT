# -*- coding: utf-8 -*-
"""仅在证据核验通过后整理 v0.1.8 交付，不包含个人配置、凭证或厂商程序。"""
from pathlib import Path
import argparse
import difflib
import hashlib
import json
import shutil
import subprocess

REPO = Path(__file__).resolve().parents[2]
DEFAULT_ROOT = Path(r'C:\Users\liuss\QFluxCases\AgentInteraction20261121')
REPORT_DIR = Path(r'C:\Users\liuss\Documents\ChatGPT\AI智能体开发\CFD-Agent-Interaction-20261122')
BINARY_NAME = 'Agent-interactive-20261122.exe'


def read(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            value.update(block)
    return value.hexdigest()


def main(root):
    assert 'version = "0.1.8"' in (REPO / 'Cargo.toml').read_text(encoding='utf-8').split('[dependencies]')[0]
    proof = read(root / 'verification.json')
    assert proof['status'] == 'passed'
    assert '108 passed; 0 failed; 2 ignored' in (root / 'evidence/regression-final.log').read_text(encoding='utf-8')
    assert 'Finished `release`' in (root / 'evidence/release-build.log').read_text(encoding='utf-8')
    live = [json.loads(line) for line in (root / 'observations-live-model.jsonl').read_text(encoding='utf-8').splitlines()]
    assert len(live) == 1 and live[0]['response']['content'] == '交互模块连接正常。'
    assert not live[0]['response']['calls']
    binary = REPO / 'target/release/qflux-agent.exe'
    output = REPO / 'dist' / BINARY_NAME
    output.parent.mkdir(exist_ok=True)
    if output.exists() and digest(output) != digest(binary):
        raise FileExistsError('同名交付已存在且内容不同，请另取版本名，不覆盖旧二进制')
    shutil.copy2(binary, output)
    assert digest(output) == digest(binary)
    # 快照包含构建所需资源，差异仅比较本轮前已备份的代码及本轮新增代码。
    files = [REPO / name for name in ['Cargo.toml', 'Cargo.lock', 'README.md']]
    files += [file for folder in ['src', 'validation', 'assets'] for file in (REPO / folder).rglob('*')
              if file.is_file() and '__pycache__' not in file.parts and file.suffix != '.pyc']
    after = root / 'source-after'
    hashes = {}
    for file in files:
        relative = file.relative_to(REPO)
        target = after / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(file, target)
        hashes[relative.as_posix()] = digest(file)
    before = root / 'source-before'
    old = {file.relative_to(before).as_posix(): file for file in before.rglob('*') if file.is_file()}
    patch, changed = [], []
    for name in sorted(set(old) | {name for name in hashes if not name.startswith('assets/')}):
        a, b = old.get(name), after / name
        aa = a.read_bytes() if a else b''
        bb = b.read_bytes() if b.exists() else b''
        if aa == bb:
            continue
        changed.append(name)
        patch.extend(difflib.unified_diff(aa.decode('utf-8').splitlines(keepends=True),
                     bb.decode('utf-8').splitlines(keepends=True), fromfile='a/' + name if a else '/dev/null', tofile='b/' + name))
    (root / 'interaction-vs-v017.patch').write_text(''.join(patch), encoding='utf-8')
    (root / 'source-after-sha256.json').write_text(json.dumps(hashes, ensure_ascii=False, indent=2), encoding='utf-8')
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=REPO, text=True).strip()
    metadata = dict(version='0.1.8', head=head, committed=False, source=str(REPO), binary=str(output),
                    bytes=output.stat().st_size, sha256=digest(output), changes=changed,
                    source_before=str(before), source_after=str(after), evidence_root=str(root))
    (root / 'delivery.json').write_text(json.dumps(metadata, ensure_ascii=False, indent=2), encoding='utf-8')
    metrics = proof['solver']
    mesh = proof['meshes']
    cells = mesh['发布版直管']['cells']
    report = f'''# Agent v0.1.8：消息排队、立即插入与原生过程窗口

**已实现消息排队、↪ 立即插入、模型请求取消、FreeCAD/Gmsh 可选原生窗口，并完成程序与真实工具数据复验。原生窗口截图及鼠标操作验收仍未完成。**

交付日期：2026-11-22。源码直接修改于 `{REPO}`，HEAD `{head}`，尚未提交 Git，保留此前已有修改。可执行文件：`{output}`；大小 {output.stat().st_size:,} 字节；SHA256 `{digest(output)}`。

## 使用方式

| 入口 | 用法 |
|---|---|
| 运行时“加入队列” | 文字、附件一起排队，当前轮完成后依次发送；可编辑、删除和上移 |
| 草稿或待发送条目旁的 ↪ | 中断当前回答/本次本地操作，等待退出后优先发送；其他消息保留 |
| 停止 | 取消当前轮并暂停队列；点击“继续队列”恢复 |
| 输入区“过程窗口” | 按工具设置、本次打开、本次关闭；每条排队消息保留自己的选择 |
| 设置页几何/网格 | 分别设置 FreeCAD/Gmsh 是否显示过程窗口，默认关闭 |
| 查看工具窗口 | Windows 将对应工具窗口带到前台；窗口未创建、已关闭或系统拒绝切换时给出提示 |

队列最多 32 条，绑定案例；切换到其他案例不会自动执行旧消息。编辑为空的无附件消息会暂停，防止误发。待发送消息保存在当前应用内存中，重启不自动恢复执行。中断保留已生成的对话片段、工具记录和已验证进展，未完成的工具分片不会执行。

## 交互与执行实现

- UI 只在旧轮次确认结束并处理完旧事件后派发下一条；不并发启动两个修改同一案例的 Agent 任务。
- OpenAI 兼容接口和 Ollama 共用可取消 HTTP 流，在等待首字、文本和工具分片期间轮询取消；释放请求/响应，不留下持续向界面输出的旧读线程。服务端是否停止推理或计费由其接口实现决定。
- 中断工具调用后补齐必要的协议结果；原任务上下文保留，新明确指令优先。队列暂停依据本轮终态，避免旧 Failed 状态让后续普通问答永久暂停。
- 本地操作按本任务进程树停止；Windows 使用原有 taskkill，Unix 增加独立进程组终止。Linux 分支未在本轮实跑。
- MCP 发取消通知并等待原请求返回，状态不确定时暂停队列，不能声称外部计算已经停止。本地 stdio 模拟服务验证了通知携带原请求 ID 并等待响应；没有实测任意厂商 MCP 均支持立即停止。
- FreeCAD 在 GUI 执行原建模脚本，顶层关键语句后刷新已有文档；只使用内核 Shape 且未建立显示对象的脚本可能仍是空视图。复杂单次布尔运算期间不保证连续重绘。
- Gmsh GUI 使用所选外部 Python 的 gmsh/FLTK，在真实的 1D、2D、3D 生成阶段刷新，显示真实日志。没有假进度条或逐单元动画承诺。
- 操作完成后原生窗口保留供查看，独立控制器结束，Agent 继续产物回读。提前关窗且无完成状态按失败处理。自定义命令模板未适配窗口模式时明确拒绝，不能静默丢弃模板参数。
- Rust 新增的是调度、控制与事件管理；几何、网格和 CFD 仍由 FreeCAD、Gmsh、QFlux 完成。

## 自动测试与真实工具证据

最终 `cargo test --locked`：**108 passed / 0 failed / 2 ignored**。两个 ignored 分别为显式真实工具驱动和离屏截图生成器；本轮已经显式运行真实工具驱动。`cargo build --release --locked`、修复文件 rustfmt、Python AST、git diff --check 通过。

新增 8 个自动测试覆盖队列顺序、优先插入、编辑与附件、暂停、案例绑定、小窗口布局、HTTP 六种中断组合、Agent 上下文续接及 MCP 取消通知。端到端中断测试确认旧工具调用不执行、新消息包含原目标和中断片段。最小界面 440×600 下检查了排队、插入、停止和暂停入口的位置。

直接调用生产工具入口，共核对 {proof['observations']} 条观察：{proof['normal_tool_steps']} 个正常步骤、7 个反例拒绝，以及 3 个测试适配器保护性拒绝。反例包括 FreeCAD 脚本异常、Gmsh 非法输入、工具路径缺失、运行中的两种 GUI 工具取消；取消探针在启动 5 秒后发信号，总耗时约 5.5 秒，两次子进程均已退出，没有标记完成。

发布版控制器通过实际 release EXE 的 `--preview-job` 运行，验证 Windows GUI 子系统下的日志管道、窗口保留和后续产物校验。工具版本：FreeCAD 1.1.1；后台 Gmsh CLI 4.15.0；GUI Python API 4.15.2，支持 FLTK。

| 样本 | 维度 | 单元数 | 最小 SICN |
|---|---:|---:|---:|
| 后台直管 | 3 | {mesh['background']['cells']} | {mesh['background']['min_sicn']:.7g} |
| 发布版可视直管 | 3 | {cells} | {mesh['发布版直管']['min_sicn']:.7g} |
| 可视平面 | 2 | {mesh['plane']['cells']} | {mesh['plane']['min_sicn']:.7g} |

后台与 GUI 使用的 Gmsh 版本不同，体单元数相差 80 个（约 1.85%），不能声称开关窗口得到完全相同的离散网格。已核对尺寸均为 0.12×0.01×0.01 m，体域及 inlet/outlet/wall_duct 命名一致。最小 SICN 正值检查不等于所有工程网格质量指标均已验收。

本轮直管脚本分别生成 FreeCAD CAD 和同尺寸的 Gmsh OCC 几何；窗口适配复验不扩大为任意复杂 CAD 导入链路验证。发布版新目录中的网格随后实际转换 CGNS、组装 QFX、串行求解并回读，未用旧工程证明新网格求解。

### 发布版独立求解结果

物理为稳态层流水直管，入口 0.01 m/s、出口表压 0 Pa，ρ=997 kg/m³、μ=0.00089 Pa·s，能量关闭，无棱柱层，未做网格无关性或实验对照。

- 体单元：{cells}；最后迭代：{metrics['iteration']}；最大残差：{metrics['max_residual']:.7g}，低于统一基准 1e-5。
- QFX 实际逐方程门槛由官方 API 读取：continuity=1e-4，U.x/U.y/U.z=1e-5，同时检查，未混淆为全部原生门槛均是 1e-5。
- 同步监测的质量不平衡：{metrics['mass_imbalance_percent']:.7g}%，按 `abs(m_in+m_out)/abs(m_in)×100%`，低于本样本 0.1% 门槛。
- 独立末场打开、区域、pressure / velocitymagnitude 数量和有限值检查通过，字段数与 {cells} 单元一致。
- 最终场：`{metrics['field']['current_result']}`；当前归档：`{proof['latest_archive']}`。源 QFX、核心 CASE、场及归档文件均保留 SHA256 证据。

真实已配置模型另外完成一次合成连接提示，返回“交互模块连接正常。”，未返回工具调用；没有把本地模拟模型测试说成对所有自然语言 CFD 任务的验证。

## 测试中发现及修正的事项

1. 原 Gmsh 包不能设置 General.Title；已删除该选项。Gmsh 解析非法 .geo 可能仅记录错误并继续生成空网格；增加 logger 错误检查，独立网格验收仍保留。最终发布版清晰拒绝该输入。
2. 发布版第一次复验误用了已有输出目录，外部适配器拒绝覆盖 CGNS、QFX 与检查目录，共 3 项失败。日志原样保留，分类为测试输入/适配器保护行为。随后用全新“发布版直管”目录复跑，9 个生产工具步骤全通过；未关闭覆盖保护或沿用旧文件冒充通过。
3. 本地快速响应 HTTP 模拟服务在压力测试中暴露过响应时序异常，保留诊断日志。改为独立 I/O 调度，模拟服务严格读取并校验完整请求；协议异常不再按普通可重试请求错误处理，避免重试掩盖工具计划。最终回归和真实模型接口通过；不据此声称所有网络和第三方服务均无故障。

## 原生视觉验收限制

computer-use 的 `list_windows` 连续超时，按技能恢复流程进行重试、重置及最后重试后仍失败。本次遵守 [computer-use SKILL.md](C:/Users/liuss/.codex/plugins/cache/openai-bundled/computer-use/26.1117.31558/skills/computer-use/SKILL.md) 引用的 [恢复规则](C:/Users/liuss/.codex/plugins/cache/openai-bundled/computer-use/26.1117.31558/docs/guidance.md)："then stop and report that the Windows Computer Use helper may have failed"。

因此未继续使用旧坐标或伪造截图通过。已记录各工具窗口 PID、标题和原生窗口句柄（`window-processes-before-cleanup.json`），说明真实窗口被创建；该证据不能证明每个中间画面都清晰可见，也不能代替“查看工具窗口”按钮的鼠标体验验收。测试后仅关闭了路径、PID 和启动时间均匹配本轮记录的测试窗口，未操作用户其他工具会话。

## 文件及复现

- `{root}`：完整观察、日志、独立案例及结果；源代码前后快照、散列、差异补丁也在此目录。
- `delivery.json`、`verification.json`：交付和验收清单；`interaction-vs-v017.patch`：本轮相对修复前快照的源码差异。相对 Git HEAD 的全部差异还包含此前工作，不能全归到本轮。
- 原 v0.1.7 交付程序保留；旧交付脚本增加版本检查，避免把新程序误标为旧版本。
- 未修改私有配置、API Key、全局技能包或厂商安装。GUI 预览默认关闭；本机可直接在输入区选择本次打开，Gmsh Python 当前环境已具备 FLTK。其他机器须安装自己的匹配运行时。

```powershell
cargo test --locked
cargo build --release --locked
python validation/interaction/verify.py --root "{root}"
```

真实工具复跑必须用全新目录准备计划，显式设置 `QFLUX_AUDIT_PLAN` 与指向生产 EXE 的 `QFLUX_AGENT_PREVIEW_HOST`，再运行 ignored 验收驱动；不要覆盖原始案例。Windows 已实跑，Linux 的进程组、窗口显示和依赖环境尚未实跑。ICEM CFD 尚未适配此原生可视化入口。
'''
    (root / 'INTERACTION-REPORT.md').write_text(report, encoding='utf-8')
    REPORT_DIR.mkdir(parents=True, exist_ok=True)
    for name in ['INTERACTION-REPORT.md', 'delivery.json', 'verification.json',
                 'source-after-sha256.json', 'interaction-vs-v017.patch', 'window-processes-before-cleanup.json']:
        shutil.copy2(root / name, REPORT_DIR / name)
    print(json.dumps(dict(binary=str(output), sha256=digest(output), report=str(REPORT_DIR / 'INTERACTION-REPORT.md'), changed_files=len(changed)), ensure_ascii=False))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=DEFAULT_ROOT)
    try:
        main(parser.parse_args().root)
    except (OSError, ValueError, KeyError, AssertionError) as error:
        raise SystemExit(f'交互版交付失败：{error}') from error
