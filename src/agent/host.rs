//! QFLUX 宿主准入、绑定、进程检测与重连。
use super::*;

/// 首次启动时注册可能晚于侧车短探测；等待期间继续响应取消，不重复拉起 GUI。
const GUI_STARTUP_SECS: u64 = 90;

impl Agent {
    /// 宿主控制工具是否放行：以求解前置证据为准，而不是模型的主观判断。
    pub(super) fn qflux_host_ready(&self) -> bool {
        qflux_host_allowed(
            &self.wf,
            has_qflux_project(&qflux_case_root(&self.cfg, &self.wf)),
        )
    }

    /// 控制前核验宿主；只在真实注册后放行，进程启动成功不等于监听就绪。
    #[cfg(test)]
    pub(super) fn ensure_qflux_host(&mut self, tool: &str) -> anyhow::Result<()> {
        self.ensure_qflux_target(tool, None, self.cfg.qflux.live_gui)
    }

    /// 列出当前 QFLUX 宿主；gui_only 时只保留 GUI 类型。每次调用即时借用，不跨重连持有。
    pub(super) fn qflux_host_list(&self, gui_only: bool) -> anyhow::Result<Vec<String>> {
        let content =
            self.mcp
                .call_status("mcp__qflux-mcp__list_qflux_hosts", "{}", &self.cancel)?;
        if gui_only {
            qflux_gui_host_ids(&content)
        } else {
            qflux_host_ids(&content)
        }
    }

    /// 宿主空闲等待：状态查询超时说明宿主正在计算（长时运算属正常现象），
    /// 按 3 秒间隔继续轮询，而不是直接判定失败。
    /// `budget = None` 表示不限时（仅由用户取消结束）；其它错误立即返回。
    pub(super) fn call_status_wait(
        &self,
        full: &str,
        args_json: &str,
        budget: Option<std::time::Duration>,
    ) -> anyhow::Result<String> {
        let started = std::time::Instant::now();
        let deadline = budget.map(|b| started + b);
        let mut noted_secs: Option<u64> = None;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                anyhow::bail!("已取消等待 QFLUX 宿主空闲");
            }
            match self.mcp.call_status(full, args_json, &self.cancel) {
                Ok(text) => return Ok(text),
                Err(error) => {
                    // 「查不到宿主」在导入/保存大文件时也会出现，属于忙而非离线；
                    // 和超时一样进入等待，避免把正在写盘的 GUI 判成已关闭。
                    if !crate::mcp::is_timeout_error(&error) && !is_busy_status_error(&error) {
                        return Err(error);
                    }
                    if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                        let secs = budget.map(|b| b.as_secs()).unwrap_or(0);
                        anyhow::bail!(
                            "等待 QFLUX 宿主空闲超过 {secs} 秒，宿主可能正在计算、导入或保存文件；\
此工具调用已结束，未判定为离线，请勿连续重试。可先查看求解日志（solver.log）确认进度，\
待当前操作完成后再继续。底层错误：{error:#}"
                        );
                    }
                    let elapsed = started.elapsed().as_secs();
                    // 首次超时即提示；之后每 30 秒刷新已等待时长
                    if noted_secs.map_or(true, |last| elapsed >= last + 30) {
                        noted_secs = Some(elapsed);
                        let _ = self.ev.send(AgentEv::ToolLog(format!(
                            "QFLUX 正在计算、导入或保存文件，等待空闲后继续…（已等待 {elapsed} 秒）"
                        )));
                    }
                    // 轮询间隔 3 秒，期间保持可取消
                    let wake = std::time::Instant::now() + std::time::Duration::from_secs(3);
                    while std::time::Instant::now() < wake {
                        if self.cancel.load(Ordering::SeqCst) {
                            anyhow::bail!("已取消等待 QFLUX 宿主空闲");
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
            }
        }
    }

    /// 宿主列表查询的等待版本：宿主计算期间查询会超时，改为等待空闲。
    pub(super) fn qflux_host_list_wait(
        &self,
        gui_only: bool,
        budget: Option<std::time::Duration>,
    ) -> anyhow::Result<Vec<String>> {
        let content = self.call_status_wait("mcp__qflux-mcp__list_qflux_hosts", "{}", budget)?;
        if gui_only {
            qflux_gui_host_ids(&content)
        } else {
            qflux_host_ids(&content)
        }
    }

    /// 选择目标 GUI 宿主并确认可响应。
    ///
    /// 侧车在 GUI 导入/保存大文件时会短暂返回「未找到指定宿主 / 当前可用宿主：无」，
    /// 这属于忙而不是离线。此处按 PID 判断进程是否仍存活：存活就持续等待（可取消），
    /// 只有进程退出或无法识别 PID 且超过确认预算时才判定失败。
    pub(super) fn select_host_wait(&self, target: &str) -> anyhow::Result<()> {
        let started = std::time::Instant::now();
        // 无法从宿主 ID 解析 PID 时，退回固定预算，避免无限等待。
        let fallback_deadline = started + std::time::Duration::from_secs(HOST_CONFIRM_WAIT_SECS);
        let pid = host_id_pid(target);
        let mut noted_secs: Option<u64> = None;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                anyhow::bail!("已取消等待 QFLUX 宿主空闲");
            }
            let args = serde_json::json!({"host_id": target}).to_string();
            match self
                .mcp
                .call_status("mcp__qflux-mcp__select_qflux_host", &args, &self.cancel)
            {
                Ok(_) => return Ok(()),
                Err(error) => {
                    if !crate::mcp::is_timeout_error(&error) && !is_busy_status_error(&error) {
                        return Err(error);
                    }
                    if let Some(pid) = pid {
                        if !pid_alive(pid) {
                            anyhow::bail!(
                                "QFLUX 宿主 {target}（PID {pid}）进程已退出；\
未自动切换到其他窗口，请确认目标窗口后重试。底层错误：{error:#}"
                            );
                        }
                    } else if std::time::Instant::now() >= fallback_deadline {
                        anyhow::bail!(
                            "等待 QFLUX 宿主 {target} 恢复响应超过 {} 秒，\
未判定为离线；请确认窗口是否仍在导入/保存并稍后重试。底层错误：{error:#}",
                            HOST_CONFIRM_WAIT_SECS
                        );
                    }
                    let elapsed = started.elapsed().as_secs();
                    if noted_secs.map_or(true, |last| elapsed >= last + 30) {
                        noted_secs = Some(elapsed);
                        let _ = self.ev.send(AgentEv::ToolLog(format!(
                            "QFLUX 正在导入/保存/计算，等待目标窗口恢复响应…（已等待 {elapsed} 秒）"
                        )));
                    }
                    let wake = std::time::Instant::now() + std::time::Duration::from_secs(3);
                    while std::time::Instant::now() < wake {
                        if self.cancel.load(Ordering::SeqCst) {
                            anyhow::bail!("已取消等待 QFLUX 宿主空闲");
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
            }
        }
    }

    /// 已绑定宿主暂时不在列表中时，先按 PID 判活再决定是否视为离线。
    ///
    /// 导入/保存大文件会把 GUI 消息循环占满，侧车此时可能列出 0 个宿主；
    /// 只要宿主进程仍存活，就持续轮询等待其重新注册（可取消），
    /// 避免误判离线后自动拉起第二个窗口。进程退出则返回 `Ok(None)` 交由调用方处理。
    pub(super) fn wait_host_reappear(
        &self,
        target: &str,
        gui_only: bool,
    ) -> anyhow::Result<Option<Vec<String>>> {
        let Some(pid) = host_id_pid(target) else {
            // 宿主 ID 无法解析出 PID 时不做长时间等待，保持原有快速失败行为。
            return Ok(None);
        };
        if !pid_alive(pid) {
            return Ok(None);
        }
        let started = std::time::Instant::now();
        let deadline = started + std::time::Duration::from_secs(HOST_CONFIRM_WAIT_SECS);
        let mut noted_secs: Option<u64> = None;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                anyhow::bail!("已取消等待 QFLUX 宿主重新注册");
            }
            // 单次查询两秒，超时或报错都按「忙」处理，继续等待。
            match self.qflux_host_list(gui_only) {
                Ok(list) if list.iter().any(|host| host == target) => return Ok(Some(list)),
                Ok(_) => {}
                Err(_) => {}
            }
            if !pid_alive(pid) {
                return Ok(None);
            }
            if std::time::Instant::now() >= deadline {
                anyhow::bail!(
                    "等待 QFLUX 宿主 {target}（PID {pid}）重新注册超过 {} 秒，\
进程仍在但未恢复响应；请确认窗口是否仍在导入/保存，稍后重试。",
                    HOST_CONFIRM_WAIT_SECS
                );
            }
            let elapsed = started.elapsed().as_secs();
            if noted_secs.map_or(true, |last| elapsed >= last + 30) {
                noted_secs = Some(elapsed);
                let _ = self.ev.send(AgentEv::ToolLog(format!(
                    "QFLUX 宿主暂时查不到（可能正在导入/保存），进程仍在，等待重新注册…（已等待 {elapsed} 秒）"
                )));
            }
            let wake = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while std::time::Instant::now() < wake {
                if self.cancel.load(Ordering::SeqCst) {
                    anyhow::bail!("已取消等待 QFLUX 宿主重新注册");
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }

    /// 实时模式只接受 GUI 类型宿主，并在整个会话内固定目标。
    pub(super) fn ensure_qflux_target(
        &mut self,
        tool: &str,
        requested: Option<&str>,
        gui_only: bool,
    ) -> anyhow::Result<()> {
        let list_tool = "mcp__qflux-mcp__list_qflux_hosts";
        // 已发现过宿主时，超时按「GUI 正在导入/保存/计算」处理并持续等待；
        // 首次接触（尚未绑定）仍用 20 秒探测，避免真缺宿主时长时间卡住。
        let wait = Some(std::time::Duration::from_secs(HOST_CONFIRM_WAIT_SECS));
        let probe = if self.bound_gui_host.is_some() {
            None
        } else {
            Some(std::time::Duration::from_secs(HOST_STATUS_WAIT_SECS))
        };
        // 每次控制调用重新评估；上一轮遗留的改绑说明不能带到本轮
        self.rebind_note = None;
        // 记录「唯一宿主离线→自动拉起→改绑」的旧宿主，仅用于生成一次性说明
        let mut offline_rebind: Option<String> = None;
        // 首次列出宿主；只有「工具缺失」（qflux-mcp 未连接）才触发破坏性自动恢复
        // （重连/拉起宿主）。工具存在但调用超时（如 GUI 正在计算）只等待宿主空闲，
        // 绝不重启 sidecar 或关掉正在计算的宿主。
        let missing_tool = !self.mcp.has_tool(list_tool);
        let mut hosts = match self.qflux_host_list_wait(gui_only, probe) {
            Ok(hosts) => hosts,
            Err(first_error) => {
                // os error 232（管道正在被关闭）说明 qflux-mcp 侧车进程已退出。
                // 此时工具清单可能仍是缓存，不能按「宿主忙」处理，必须重建连接。
                let pipe_closed = pipe_closed_error(&first_error);
                if pipe_closed {
                    let _ = self.ev.send(AgentEv::ToolLog(
                        "qflux-mcp 管道已断开（侧车进程可能已退出），正在重连".into(),
                    ));
                }
                if !missing_tool && !pipe_closed {
                    anyhow::bail!("{first_error:#}；宿主可能正忙（如计算中），未重启宿主或拉起新窗口，请等待当前操作空闲后重试。");
                }
                if !self.cfg.qflux.auto_host {
                    anyhow::bail!("{first_error:#}；自动启动宿主已关闭，请在设置页开启后重试，或先手动启动 QFLUX 监听。");
                }
                if self.host_tried && !pipe_closed {
                    anyhow::bail!("本轮已尝试自动恢复 QFLUX MCP 与宿主，仍不可用：{first_error:#}；请检查安装根目录、许可证与监听设置。");
                }
                self.host_tried = true;
                // 1) 先重连 qflux-mcp：安装目录变更后旧路径失效是最常见的工具缺失原因
                let reconnected = self.mcp.reconnect("qflux-mcp", &self.cfg.mcp_servers);
                if let Some(count) = reconnected {
                    let _ = self.ev.send(AgentEv::ToolLog(format!(
                        "qflux-mcp 已重连（工具 {count} 个），重新核验宿主"
                    )));
                }
                // 2) 重连成功后轮询宿主注册（最多 10 秒），工具缺失时立即结束轮询
                let mut found = Vec::new();
                if reconnected.is_some() {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    found =
                        poll_hosts_until(deadline, &self.cancel, || self.qflux_host_list(gui_only));
                }
                if !found.is_empty() {
                    // 恢复成功，落入下方统一的宿主选择与绑定逻辑
                    found
                } else {
                    // 3) 工具仍缺失或宿主未注册：直接拉起宿主进程（显式配置优先，其次 QFlux.exe / TF-QFLUX.exe --lc / qfxConsole.exe ui）
                    let (exe, args) =
                        resolve_host_command(&self.cfg.qflux.root, &self.cfg.qflux.host_exe)
                            .map_err(|error| {
                                anyhow::anyhow!(
                                    "QFLUX MCP 工具不可用（{first_error:#}），且{error}"
                                )
                            })?;
                    let _ = self.ev.send(AgentEv::ToolLog(format!(
                        "QFLUX MCP 工具不可用，尝试拉起宿主：{} {}",
                        exe.display(),
                        args.join(" ")
                    )));
                    let mut cmd = std::process::Command::new(&exe);
                    cmd.args(&args)
                        .current_dir(exe.parent().unwrap_or(Path::new(".")))
                        // 宿主是 GUI 进程，不继承 Agent 的标准流，避免其句柄拖延本进程退出
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    if let Err(error) = cmd.spawn() {
                        anyhow::bail!(
                            "无法启动 QFLUX 宿主：{error}（MCP 工具不可用：{first_error:#}）"
                        );
                    }
                    // 4) 重连成功的场景：工具已恢复，拉起后继续轮询宿主注册
                    if reconnected.is_some() {
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(GUI_STARTUP_SECS);
                        let found = poll_hosts_until(deadline, &self.cancel, || {
                            self.qflux_host_list(gui_only)
                        });
                        if !found.is_empty() {
                            // 恢复成功，落入下方统一的宿主选择与绑定逻辑
                            found
                        } else {
                            anyhow::bail!("已自动拉起宿主并重连 qflux-mcp，但宿主仍未注册（原错误：{first_error:#}）；请检查监听、许可证后重试。");
                        }
                    } else {
                        anyhow::bail!("已尝试自动拉起宿主，但 qflux-mcp 仍未恢复（原错误：{first_error:#}）；请检查设置页 QFLUX 安装根目录与 qflux-mcp.exe 是否可用。");
                    }
                }
            }
        };
        // 已绑定宿主但本次列表没有它：若进程仍存活，先等待其重新注册（导入/保存期间常见），
        // 不能直接当成离线走「自动拉起」，否则会误开第二个窗口。
        if hosts.is_empty() {
            // 模型显式指定目标时也要按 PID 判活，避免导入/保存期间把「暂时查不到」当成目标失效。
            let candidate = self
                .bound_gui_host
                .clone()
                .or_else(|| requested.map(str::to_string));
            if let Some(target) = candidate {
                if let Some(list) = self.wait_host_reappear(&target, gui_only)? {
                    hosts = list;
                }
            }
        }
        if gui_only {
            if let Some(id) = requested {
                if !hosts.iter().any(|host| host == id) {
                    anyhow::bail!("指定的 GUI 宿主 {id} 不可用或不是 GUI 类型；未启动其他窗口，也未切换到后台。请重新列出并选择有效目标。");
                }
            }
        }
        if gui_only && requested.is_none() {
            if let Some(bound) = self.bound_gui_host.clone() {
                if !hosts.contains(&bound) {
                    if !hosts.is_empty() {
                        // 还有其他 GUI 在场：坚持不悄悄换窗口，交给用户明确选择
                        anyhow::bail!("原绑定的 QFLUX GUI 宿主 {bound} 已离线；不会自动改到其他窗口或后台进程。请列出宿主后明确选择目标。");
                    }
                    // 唯一宿主已被关闭：先解除旧绑定，允许落入下方「0 宿主」分支自动重新拉起。
                    // 拉起后必然是新宿主，不能沿用旧 id；仅在无其他 GUI 时解除，
                    // 避免把操作切换到另一个已打开的窗口。
                    offline_rebind = Some(bound.clone());
                    self.bound_gui_host = None;
                }
            }
        }
        if hosts.is_empty() {
            if !self.cfg.qflux.auto_host {
                anyhow::bail!("QFLUX MCP 已连接，但宿主为 0；自动启动已关闭。请启动 QFLUX 监听后重试，未执行本次控制操作。");
            }
            if self.host_tried {
                // 唯一宿主在本轮早些时候被关闭（旧绑定已解除）：允许再拉起一次。
                // 否则同一轮内关闭唯一窗口后，后续控制操作会被永久挡住。
                if offline_rebind.is_some() && !self.rebind_retried {
                    self.rebind_retried = true;
                } else {
                    anyhow::bail!("本轮已尝试启动 QFLUX，仍无可控制宿主；请检查监听与许可证，未重复启动进程。");
                }
            }
            // 已有 GUI 进程但没注册为宿主：再起一个 --lc 实例会被单实例机制顶掉，
            // 实测表现为「注册后立刻退出」，随后 select 报「当前可用宿主：无」。
            // 这里直接给出可操作提示，既不制造假宿主，也不占用本轮的一次性拉起配额。
            // 例外：原绑定宿主刚离线（offline_rebind）属于正常改绑，不能被其他窗口挡住。
            let existing = if offline_rebind.is_none() {
                running_qflux_processes()
            } else {
                Vec::new()
            };
            if !existing.is_empty() {
                let list = existing
                    .iter()
                    .map(|(pid, name)| format!("{name}(PID {pid})"))
                    .collect::<Vec<_>>()
                    .join("、");
                anyhow::bail!(
                    "检测到 {} 个 QFLUX 窗口正在运行，但都未注册为本地控制宿主：{}。\
这些窗口没有以 --lc 启动，直接再拉起会被单实例机制顶掉（实测会注册后立刻退出）。\
请先关闭这些窗口再重试，本程序会用 --lc 重新拉起；本次未启动新进程，也未执行控制操作。",
                    existing.len(),
                    list
                );
            }
            self.host_tried = true;
            // 优先让 qflux-mcp 侧车自行拉起宿主（它知道 QFLUX.exe 位置与 --lc 参数）；
            // 但部分侧车版本没有 ensure_qflux_host（只提供 list/inspect/select），缺省时
            // 直接走本地回退，避免把「工具不存在」误报成「可执行文件缺失」。
            let ensure_tool = "mcp__qflux-mcp__ensure_qflux_host";
            // 显式指定 GUI，或只有 TF-QFLUX.exe 时，使用本地已解析的启动入口。
            // 此类安装的侧车可能将缺少旧文件名 QFlux.exe 错报为缺少软件。
            let root = Path::new(self.cfg.qflux.root.trim());
            let use_local = !self.cfg.qflux.host_exe.trim().is_empty()
                || (!root.join("QFlux.exe").is_file() && root.join("TF-QFLUX.exe").is_file());
            if !use_local && self.mcp.defs().iter().any(|tool| tool.name == ensure_tool) {
                let _ = self.mcp.call_long(
                    ensure_tool,
                    &serde_json::json!({"wait_timeout_sec": GUI_STARTUP_SECS}).to_string(),
                    &self.cancel,
                );
                hosts = self.qflux_host_list(gui_only)?;
                if hosts.is_empty() && !running_qflux_processes().is_empty() {
                    anyhow::bail!("QFLUX 窗口已启动但尚未完成注册，未重复启动；请核对监听状态");
                }
            }
            if hosts.is_empty() {
                // 回退：Agent 本地直接拉起（显式配置优先，其次 QFlux.exe / TF-QFLUX.exe --lc / qfxConsole.exe ui）
                let (exe, args) =
                    resolve_host_command(&self.cfg.qflux.root, &self.cfg.qflux.host_exe)
                        .map_err(|error| anyhow::anyhow!("QFLUX MCP 已连接，但{error}"))?;
                let _ = self.ev.send(AgentEv::ToolLog(format!(
                    "尝试启动 QFLUX 监听：{} {}",
                    exe.display(),
                    args.join(" ")
                )));
                let mut cmd = std::process::Command::new(&exe);
                cmd.args(&args)
                    .current_dir(exe.parent().unwrap_or(Path::new(".")))
                    // 宿主是 GUI 进程，不继承 Agent 的标准流，避免其句柄拖延本进程退出
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                let mut child = cmd
                    .spawn()
                    .map_err(|error| anyhow::anyhow!("无法启动 QFLUX 宿主：{error}"))?;
                // 每次状态查询限时两秒，总轮询受墙钟截止时间约束。
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(GUI_STARTUP_SECS);
                let mut exit_status = None;
                while hosts.is_empty() && std::time::Instant::now() < deadline {
                    if self.cancel.load(Ordering::SeqCst) {
                        anyhow::bail!("已取消 QFLUX 宿主就绪检查；已启动的 GUI 请自行核对状态");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if exit_status.is_none() {
                        exit_status = child.try_wait().ok().flatten();
                    }
                    hosts = self.qflux_host_list(gui_only)?;
                }
                if hosts.is_empty() {
                    // 区分“入口已退出（如 qfxConsole 转调失败）”与“进程还在但没监听”，
                    // 避免把退出码 0 误报成软件异常。
                    let reason = match exit_status {
                        Some(status) => format!(
                            "拉起进程已退出（{status}），该入口可能不支持监听；请在设置页指定 TF-QFLUX.exe 等带 --lc 的 GUI 入口"
                        ),
                        None => "拉起进程仍在运行，但未注册为宿主；请检查软件版本、许可证与本地控制监听设置".to_string(),
                    };
                    anyhow::bail!("QFLUX MCP 通道正常，但启动后仍未发现监听宿主。{reason}。已拦截本次控制操作，不代表求解器计算失败。");
                }
                let _ = self
                    .ev
                    .send(AgentEv::ToolLog("已核验 QFLUX 宿主注册成功".into()));
            }
        }
        if gui_only {
            let target = if let Some(id) = requested {
                if !hosts.iter().any(|host| host == id) {
                    anyhow::bail!("目标 {id} 不是当前可用的 QFLUX GUI 宿主；实时模式不能选择控制台宿主。可用 GUI：{}", hosts.join("、"));
                }
                id.to_string()
            } else if let Some(bound) = &self.bound_gui_host {
                bound.clone()
            } else if hosts.len() == 1 {
                hosts[0].clone()
            } else {
                anyhow::bail!(
                    "发现多个 QFLUX GUI：{}。请先调用 select_qflux_host 指定窗口，未执行操作。",
                    hosts.join("、")
                );
            };
            if self.cancel.load(Ordering::SeqCst) {
                anyhow::bail!("已取消 GUI 绑定检查");
            }
            // 选择并确认目标宿主；GUI 导入/保存期间会短暂查不到宿主，
            // 只要对应进程仍存活就持续等待，不按离线处理。
            self.select_host_wait(&target)?;
            self.call_status_wait("mcp__qflux-mcp__get_qflux_host_info", "{}", wait)?;
            let changed = self.bound_gui_host.as_deref() != Some(target.as_str());
            self.bound_gui_host = Some(target.clone());
            if let Some(old) = offline_rebind {
                if old != target {
                    // 明确告知模型：新宿主是本程序为接续任务自动拉起的，不是用户的其他窗口
                    self.rebind_note = Some(format!(
                        "原绑定的宿主 {old} 已离线，且当时没有其他 QFLUX GUI；本程序已自动重新拉起并绑定新宿主 {target}。\
该窗口不是用户原有窗口，可直接继续操作；但它是空工程，需重新打开工程文件后继续，\
并在回复中用一句话说明原窗口已关闭及新宿主 PID。"
                    ));
                }
            }
            // 首次绑定时请求显示目标窗口；后续短调用不反复抢走用户输入焦点。
            if changed {
                if let Ok(records) = self.mcp.call_status(list_tool, "{}", &self.cancel) {
                    if let Some(pid) = qflux_host_pid(&records, &target) {
                        let shown = reveal_qflux_gui(pid);
                        let note = if shown {
                            "已请求将目标窗口置于前台"
                        } else {
                            "系统未确认前台切换，请核对该 PID 对应窗口"
                        };
                        let _ = self
                            .ev
                            .send(AgentEv::ToolLog(format!("目标 GUI PID={pid}：{note}")));
                    }
                }
            }
            let _ = self.ev.send(AgentEv::ToolLog(format!(
                "执行目标：QFLUX GUI {target}；实时操作，不使用独立 pyQFlux"
            )));
            return Ok(());
        }
        // 显式选择由调用方指定；不会把操作悄悄切到另一个已打开的工程。
        if tool.ends_with("__select_qflux_host") {
            return Ok(());
        }
        if self
            .call_status_wait("mcp__qflux-mcp__get_qflux_host_info", "{}", wait)
            .is_ok()
        {
            return Ok(());
        }
        if hosts.len() != 1 {
            anyhow::bail!("发现 {} 个 QFLUX 宿主，但当前会话尚未选定。请先调用 select_qflux_host 明确选择目标：{}；未执行控制操作。", hosts.len(), hosts.join("、"));
        }
        self.call_status_wait(
            "mcp__qflux-mcp__select_qflux_host",
            &serde_json::json!({"host_id":hosts[0]}).to_string(),
            wait,
        )?;
        self.call_status_wait("mcp__qflux-mcp__get_qflux_host_info", "{}", wait)?;
        Ok(())
    }
}

/// 仅实际控制宿主的工具需要就绪检查；查阅 API 文档不启动 GUI。
/// 复用 workflow_config 的宿主白名单，避免两套清单在 MCP 服务改名后漂移。
/// 判断错误是否为「侧车进程已退出」导致的管道断开。
///
/// qflux-mcp 进程退出后向其 stdin 写入会得到 EPIPE；Windows 中文文案表现为
/// 「管道正在被关闭。(os error 232)」。这类错误不能按「宿主忙」处理，否则
/// 工具清单缓存会让程序一直卡在同一个失败上，只能靠重启整个助手恢复。
fn pipe_closed_error(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_lowercase();
    text.contains("os error 232")
        || text.contains("管道正在被关闭")
        || text.contains("broken pipe")
        || text.contains("epipe")
}

#[cfg(test)]
mod pipe_tests {
    use super::*;

    #[test]
    fn pipe_closed_error_detects_sidecar_exit() {
        assert!(pipe_closed_error(&anyhow::anyhow!(
            "向 MCP 服务器 qflux-mcp 写入失败：管道正在被关闭。(os error 232)"
        )));
        assert!(pipe_closed_error(&anyhow::anyhow!("write failed: Broken pipe")));
        assert!(!pipe_closed_error(&anyhow::anyhow!("等待宿主响应超过 20 秒")));
    }
}

/// 仅在 ensure_qflux_target 成功返回后使用。非 GUI 和其他服务仍由各自的 MCP 处理。
pub(super) fn verified_control_receipt(name: &str, live: bool, bound: Option<&str>) -> Option<String> {
    if !live || !matches!(name, "mcp__qflux-mcp__ensure_qflux_host" | "mcp__qflux-mcp__select_qflux_host") {
        return None;
    }
    let id = bound.filter(|v| !v.is_empty())?;
    Some(serde_json::json!({"host_id":id,"host_type":"gui","selected":true,"verified":true}).to_string())
}

/// 首次选中宿主不算切换；原有绑定消失或变更时，旧脚本必须暂停。
pub(super) fn gui_target_changed(old: Option<&str>, new: Option<&str>) -> bool {
    old.is_some() && old != new
}

pub(super) fn qflux_requires_host(name: &str) -> bool {
    crate::workflow_config::is_host_control_tool(name)
}

/// 宿主控制工具的阶段白名单：满足任一条件才允许拉起/绑定 QFLUX。
/// 1) 本会话网格已完成（下一步前处理必须用 GUI）；
/// 2) 工作流已推进到前处理及之后；
/// 3) 案例目录中已存在 QFLUX 工程（续算或打开已有工程）。
///
/// 新建任务在几何建模、网格划分阶段不满足以上任何一条，宿主工具因此既不
/// 下发给模型，也会在调用入口被拒绝。
pub(super) fn qflux_host_allowed(wf: &Workflow, has_project: bool) -> bool {
    // 通用命令可改变进度条，但阶段名称不能使已失效的网格重新通过验收。
    wf.mesh_done || has_project || (
        matches!(wf.acceptance[1], crate::reuse::Acceptance::Pending)
        && matches!(wf.stage, Stage::Preprocess | Stage::Partition | Stage::Solve | Stage::Post | Stage::Done)
    )
}

/// 门禁放行依据：把内存标志、阶段与工程文件证据写成可审计的一句话。
pub(super) fn qflux_host_evidence(wf: &Workflow, has_project: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if wf.mesh_done {
        parts.push("本会话网格已完成".to_string());
    }
    if matches!(
        wf.stage,
        Stage::Preprocess | Stage::Partition | Stage::Solve | Stage::Post | Stage::Done
    ) {
        parts.push(format!("阶段已进入{}", wf.stage.label()));
    }
    if has_project {
        parts.push("03_project 存在真实 .qfx/.memory 工程".to_string());
    }
    if parts.is_empty() {
        "依据：宿主放行条件成立".to_string()
    } else {
        format!("依据：{}", parts.join("；"))
    }
}

/// 案例目录（未建立案例时回退到工作目录），用于探测已有工程。
pub(super) fn qflux_case_root(cfg: &Config, wf: &Workflow) -> PathBuf {
    let case = wf.case_dir.trim();
    if case.is_empty() {
        PathBuf::from(&cfg.workspace)
    } else {
        PathBuf::from(case)
    }
}

/// 工程文件必须像真实产物，不能是 write_file 写入的占位文本。
/// .qfx：兼容 ustar 和带 TENFONG 项目清单的 HDF5 工程，且不小于 1 KiB；
/// .memory：求解 case 二进制，要求不小于 4 KiB。
pub(super) fn is_real_qflux_project_file(path: &Path, name: &str) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if name.ends_with(".qfx") {
        meta.len() >= 1024 && (crate::adapters::is_tar_archive(path) || crate::adapters::is_qflux_hdf_project(path))
    } else if name.ends_with(".memory") {
        meta.len() >= 4096
    } else {
        false
    }
}

/// 案例目录中是否已有 QFLUX 工程：03_project 下层级不超过 4 的真实 .qfx 或 .memory。
/// 只认真实产物：.qfx 须符合已知工程格式且不小于 1 KiB，
/// .memory 求解 case 不小于 4 KiB；空文件或一行文本占位不视为已有工程，
/// 避免模型用 write_file 写一个空/占位 .qfx 伪造证据绕过宿主门禁。
/// 只扫描 03_project 且限制 4 层，避免大案例目录拖慢每轮工具下发。
pub(super) fn has_qflux_project(root: &Path) -> bool {
    fn scan(dir: &Path, depth: u8) -> bool {
        if depth == 0 {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if scan(&path, depth - 1) {
                    return true;
                }
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let name = name.to_lowercase();
            if is_real_qflux_project_file(&path, &name) {
                return true;
            }
        }
        false
    }
    scan(&root.join("03_project"), 4)
}

/// 从真实 JSON 对象取宿主 ID；拒绝说明文本里出现 host_id 就算注册成功。
/// 按已验证的宿主 ID 查 PID，不按窗口标题猜测目标。
/// 侧车在 GUI 忙碌（导入/保存/计算占满消息循环）时会返回「查不到宿主」，
/// 这类响应属于忙，不是宿主已关闭，应和超时一样进入等待。
pub(super) fn is_busy_status_error(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_ascii_lowercase();
    [
        "未找到指定宿主",
        "当前可用宿主",
        "没有可用宿主",
        "找不到宿主",
        "no available host",
        "host not found",
    ]
    .iter()
    .any(|key| text.contains(key))
}

/// 从宿主 ID（形如 `gui-38484`）解析出 GUI 进程 PID。
/// 侧车用进程号作为宿主 ID 的后缀；解析失败时返回 None，由调用方按未知处理。
pub(super) fn host_id_pid(target: &str) -> Option<u32> {
    let (prefix, pid) = target.rsplit_once('-')?;
    // 只有 GUI 宿主（gui-进程号）能按 PID 判活；控制台等其它宿主不做推断。
    if !prefix.eq_ignore_ascii_case("gui") {
        return None;
    }
    pid.parse().ok().filter(|pid: &u32| *pid > 0)
}

/// 判断 PID 对应进程是否仍存活，仅用于区分「宿主忙」与「宿主已退出」。
/// 存活只代表进程在，不代表 GUI 响应；进程不存在才判定宿主离线。
#[cfg(windows)]
pub(crate) fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code) != 0;
        CloseHandle(handle);
        ok && code == STILL_ACTIVE as u32
    }
}

#[cfg(not(windows))]
pub(crate) fn pid_alive(pid: u32) -> bool {
    // Linux/macOS 上直接检查进程是否存在；0 号信号不发送、只做权限与存在性探测。
    std::process::Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// 枚举本机正在运行的 QFLUX GUI 进程（进程名, PID）。
///
/// 只读探测：用于在拉起前判断「已有窗口但没开本地控制监听」。
/// 这类窗口会占用单实例锁，再启动一个带 `--lc` 的实例会注册后立刻退出。
#[cfg(windows)]
pub(super) fn running_qflux_processes() -> Vec<(u32, String)> {
    let output = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .stdin(std::process::Stdio::null())
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    // 中文 Windows 的 tasklist 输出是 GBK，UTF-8 失败时按 GBK 再解一次。
    let text = match std::str::from_utf8(&output.stdout) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::GBK.decode(&output.stdout).0.to_string(),
    };
    parse_qflux_processes(&text)
}

/// 非 Windows 平台没有统一的进程枚举入口，按「未发现」处理，行为退回原逻辑。
#[cfg(not(windows))]
pub(super) fn running_qflux_processes() -> Vec<(u32, String)> {
    Vec::new()
}

/// 从 `tasklist /FO CSV /NH` 输出中挑出 QFLUX GUI 进程。
///
/// 排除 `pyQFlux.exe`：它是独立脚本解释器，不占 GUI 单实例锁。
pub(super) fn parse_qflux_processes(text: &str) -> Vec<(u32, String)> {
    const NAMES: [&str; 3] = ["tf-qflux.exe", "qflux.exe", "qfxconsole.exe"];
    let mut out = Vec::new();
    for line in text.lines() {
        let columns: Vec<&str> = line
            .split("\",\"")
            .map(|cell| cell.trim_matches('"'))
            .collect();
        if columns.len() < 2 {
            continue;
        }
        let name = columns[0].trim();
        if !NAMES.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        if let Ok(pid) = columns[1].trim().parse::<u32>() {
            out.push((pid, name.to_string()));
        }
    }
    out
}

pub(super) fn qflux_host_pid(content: &str, target: &str) -> Option<u32> {
    fn find(value: &serde_json::Value, target: &str) -> Option<u32> {
        match value {
            serde_json::Value::Array(items) => items.iter().find_map(|item| find(item, target)),
            serde_json::Value::Object(object) => {
                if object.get("host_id").and_then(|v| v.as_str()) == Some(target) {
                    return object
                        .get("pid")
                        .and_then(|v| v.as_u64())
                        .and_then(|pid| u32::try_from(pid).ok())
                        .filter(|pid| *pid > 0);
                }
                ["result", "hosts", "data", "host"]
                    .iter()
                    .find_map(|key| object.get(*key).and_then(|value| find(value, target)))
            }
            _ => None,
        }
    }
    serde_json::Deserializer::from_str(content)
        .into_iter::<serde_json::Value>()
        .filter_map(Result::ok)
        .find_map(|value| find(&value, target))
}

#[cfg(windows)]
pub(super) fn reveal_qflux_gui(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
            ShowWindow, SW_RESTORE,
        },
    };
    struct Target {
        pid: u32,
        window: HWND,
    }
    unsafe extern "system" fn visit(window: HWND, parameter: LPARAM) -> i32 {
        let target = &mut *(parameter as *mut Target);
        let mut owner = 0;
        GetWindowThreadProcessId(window, &mut owner);
        if owner == target.pid && IsWindowVisible(window) != 0 {
            target.window = window;
            return 0;
        }
        1
    }
    let mut target = Target {
        pid,
        window: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(visit), &mut target as *mut Target as LPARAM);
        if target.window.is_null() {
            return false;
        }
        if IsIconic(target.window) != 0 {
            ShowWindow(target.window, SW_RESTORE);
        }
        SetForegroundWindow(target.window) != 0
    }
}

#[cfg(not(windows))]
pub(super) fn reveal_qflux_gui(_pid: u32) -> bool {
    false
}

pub(super) fn qflux_host_ids(content: &str) -> anyhow::Result<Vec<String>> {
    parse_qflux_host_ids(content, false)
}

pub(super) fn qflux_gui_host_ids(content: &str) -> anyhow::Result<Vec<String>> {
    parse_qflux_host_ids(content, true)
}

pub(super) fn parse_qflux_host_ids(content: &str, gui_only: bool) -> anyhow::Result<Vec<String>> {
    fn collect(value: &serde_json::Value, ids: &mut Vec<String>, gui_only: bool) {
        match value {
            serde_json::Value::Array(items) => {
                for item in items {
                    collect(item, ids, gui_only);
                }
            }
            serde_json::Value::Object(object) => {
                let gui = object
                    .get("host_type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("gui"));
                if !gui_only || gui {
                    if let Some(id) = object
                        .get("host_id")
                        .and_then(|v| v.as_str())
                        .filter(|id| !id.trim().is_empty())
                    {
                        if !ids.iter().any(|existing| existing == id) {
                            ids.push(id.to_string());
                        }
                    }
                }
                for key in ["result", "hosts", "data", "host"] {
                    if let Some(nested) = object.get(key) {
                        collect(nested, ids, gui_only);
                    }
                }
            }
            _ => {}
        }
    }
    let mut ids = Vec::new();
    for value in serde_json::Deserializer::from_str(content).into_iter::<serde_json::Value>() {
        collect(
            &value.map_err(|error| anyhow::anyhow!("宿主列表不是可识别的 JSON：{error}"))?,
            &mut ids,
            gui_only,
        );
    }
    Ok(ids)
}

/// 兼容不同发布布局的宿主入口；无论哪种入口，都必须由 MCP 回读宿主注册状态。
///
/// 名称比较不区分大小写，因此 "qflux.exe" 同时覆盖 QFlux.exe / QFLUX.exe。
/// TenFong 安装包实际以 `TF-QFLUX.exe` 发布，且必须带 `--lc` 才会监听本地控制端口，
/// 实测裸启动只是普通 GUI、不会注册为宿主；不带此入口时，侧车报 GUI_NOT_FOUND 后
/// 本地兜底也找不到可执行文件，表现为“宿主拉起失败”。
#[cfg(test)]
pub(super) fn find_host_command(root: &str) -> Option<(PathBuf, Vec<String>)> {
    resolve_host_command(root, "").ok()
}

/// 解析宿主可执行文件与启动参数。
///
/// 优先级：设置页显式指定（绝对路径或安装根下的文件名）→ 自动探测常见入口。
/// 显式配置用于覆盖厂商改名，避免再次出现“侧车找不到 QFlux.exe、兜底也找不到”的死局。
pub(super) fn resolve_host_command(
    root: &str,
    configured: &str,
) -> anyhow::Result<(PathBuf, Vec<String>)> {
    if root.trim().is_empty() {
        anyhow::bail!("尚未配置 QFLUX 安装目录，无法定位宿主程序；请在设置页选择安装根目录");
    }
    let dir = Path::new(root.trim());
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|error| anyhow::anyhow!("无法读取 QFLUX 安装目录 {}：{error}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();

    // 1) 显式配置：绝对路径直接校验，相对项按安装根下的文件名匹配
    let configured = configured.trim();
    if !configured.is_empty() {
        let explicit = Path::new(configured);
        if explicit.is_absolute() {
            if explicit.is_file() {
                return Ok((explicit.to_path_buf(), host_args(explicit)));
            }
            anyhow::bail!(
                "设置页指定的宿主程序不存在：{}；请修正路径或留空自动探测",
                explicit.display()
            );
        }
        if let Some(path) = find_host_entry(&entries, configured) {
            return Ok((path.clone(), host_args(path)));
        }
        anyhow::bail!(
            "设置页指定的宿主程序“{configured}”不在安装目录 {} 中；请修正文件名或留空自动探测",
            dir.display()
        );
    }

    // 2) 自动探测：按优先级尝试常见入口
    for name in ["qflux.exe", "tf-qflux.exe", "qfxconsole.exe"] {
        if let Some(path) = find_host_entry(&entries, name) {
            return Ok((path.clone(), host_args(path)));
        }
    }
    anyhow::bail!(
        "安装目录 {} 中未找到宿主程序（已查找 QFlux.exe、TF-QFLUX.exe、qfxConsole.exe）；请在设置页确认安装根目录，或手动指定宿主程序",
        dir.display()
    )
}

/// 在安装目录条目中按文件名匹配（不区分大小写）
pub(super) fn find_host_entry<'a>(entries: &'a [PathBuf], name: &str) -> Option<&'a PathBuf> {
    entries.iter().find(|path| {
        path.file_name()
            .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case(name))
    })
}

/// GUI 入口参数：控制台入口用 `ui` 子命令，原生入口用 `--lc` 开启本地控制
pub(super) fn host_args(path: &Path) -> Vec<String> {
    if path.file_name().is_some_and(|file| {
        file.to_string_lossy()
            .eq_ignore_ascii_case("qfxconsole.exe")
    }) {
        vec!["ui".into()]
    } else {
        vec!["--lc".into()]
    }
}

/// 工具调用的一行摘要（显示在消息卡片上）
/// 轮询宿主注册直到截止时刻；工具报错时提前结束，返回已发现列表。
///
/// 抽成自由函数是为了让「发现即返回 / 超时返回空 / 工具报错不空转」有单测，
/// 同时避免两处调用点各自维护一份轮询策略。
pub(super) fn poll_hosts_until<F>(
    deadline: std::time::Instant,
    cancel: &AtomicBool,
    mut list: F,
) -> Vec<String>
where
    F: FnMut() -> anyhow::Result<Vec<String>>,
{
    while std::time::Instant::now() < deadline {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        match list() {
            Ok(hosts) => {
                if !hosts.is_empty() {
                    return hosts;
                }
            }
            // 工具仍未恢复，不再空转；由调用方决定是否拉起宿主。
            Err(_) => break,
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Vec::new()
}

/// 启动自检：宿主入口缺失或 MCP 组件版本不匹配时，给出可操作的提示。
///
/// - 旧版 `qflux-mcp` 只暴露 list/inspect/stop 与工程脚本接口，缺
///   ensure/select/run_qfx_python，助手无法自动拉起宿主或在 GUI 导入/保存工程；
/// - 部分安装包只带 `TF-QFLUX.exe`，而侧车与旧启动器按 `QFlux.exe` 探测，
///   会直接判定宿主离线。
pub(super) fn qflux_env_notes(cfg: &Config, mcp: &McpRegistry) -> Vec<String> {
    let mut notes = Vec::new();
    if !mcp.has_tool("mcp__qflux-mcp__list_qflux_hosts") {
        return notes;
    }

    let missing: Vec<&str> = [
        "mcp__qflux-mcp__ensure_qflux_host",
        "mcp__qflux-mcp__select_qflux_host",
        "mcp__qflux-mcp__run_qfx_python",
    ]
    .into_iter()
    .filter(|name| !mcp.has_tool(name))
    .collect();
    if !missing.is_empty() {
        notes.push(format!(
            "QFLUX MCP 组件版本不匹配：缺少 {}。助手无法自动拉起宿主或在 GUI 中导入/保存工程，请换成与本助手配套的 qflux-mcp 后再求解。",
            missing.join("、")
        ));
    }

    let root = cfg.qflux.root.trim();
    if !root.is_empty() {
        let dir = Path::new(root);
        if dir.is_dir() && !dir.join("QFlux.exe").exists() && dir.join("TF-QFLUX.exe").exists() {
            notes.push(
                "安装目录只有 TF-QFLUX.exe，没有旧启动器探测的 QFlux.exe。两者功能等价（TF-QFLUX 为 TenFong 实际发布名），无需手动创建别名：侧车探测会报缺失，但助手会自动回退拉起 TF-QFLUX.exe --lc 并核验注册。"
                    .into(),
            );
        }
    }
    notes
}
