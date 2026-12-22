//! 标准执行边界。调用者已取得授权并选择本机宿主；预检目录不能构造传输通道。
use anyhow::{ensure, Context, Result};

/// 只绑定内置且端口匹配的动作，不允许附加清单或表单授予执行权限。
pub(super) fn capability(name: &str, input: &str, output: &str) -> Result<()> {
    let (provider, action) = name.split_once('/').context("缺少适配器编号")?;
    let entry = super::builtin()
        .providers
        .iter()
        .find(|p| p.id == provider)
        .and_then(|p| p.actions.iter().find(|a| a.id == action))
        .context("未声明的内置能力")?;
    ensure!(
        entry.inputs == [input] && entry.output == output,
        "{name} 端口版本与执行器不一致"
    );
    Ok(())
}

/// 传输由受控工具提供，最多调用一次。作业号不是完成标志；只有 collect 可以签发下游产物。
pub(super) trait ExecutionAdapter {
    type Job;
    type Reply;
    type Output;

    fn describe(&self) -> Result<()>;
    fn probe(&self) -> Result<()>;
    fn validate(&self, operation: &str) -> Result<Self::Job>;
    fn submit(
        &self,
        job: &Self::Job,
        send: impl FnOnce() -> Result<Self::Reply>,
    ) -> Result<Self::Reply>;
    fn status(
        &self,
        job: &Self::Job,
        query: impl FnOnce() -> Result<Self::Reply>,
    ) -> Result<Self::Reply>;
    fn cancel(
        &self,
        job: &Self::Job,
        task: u64,
        send: impl FnOnce() -> Result<Self::Reply>,
    ) -> Result<Self::Reply>;
    fn collect(&self, job: &Self::Job) -> Result<Self::Output>;
}

/// 统一入口不实现第二套工作流状态。只有 launch 可以创建新作业；恢复只能使用传入的旧绑定。
pub(super) struct Dispatcher<'a, A: ExecutionAdapter>(pub(super) &'a A);

impl<A: ExecutionAdapter> Dispatcher<'_, A> {
    fn live(&self) -> Result<()> {
        self.0.describe()?;
        self.0.probe()
    }
    pub(super) fn launch(
        &self,
        op: &str,
        send: impl FnOnce() -> Result<A::Reply>,
    ) -> Result<A::Reply> {
        self.live()?;
        let job = self.0.validate(op)?;
        self.0.submit(&job, send)
    }
    pub(super) fn status(
        &self,
        job: &A::Job,
        query: impl FnOnce() -> Result<A::Reply>,
    ) -> Result<A::Reply> {
        self.live()?;
        self.0.status(job, query)
    }
    pub(super) fn cancel(
        &self,
        job: &A::Job,
        task: u64,
        send: impl FnOnce() -> Result<A::Reply>,
    ) -> Result<A::Reply> {
        ensure!(task > 0, "必须指定有效任务号");
        self.live()?;
        self.0.cancel(job, task, send)
    }
    /// 首次签收验证宿主，已签收的历史证据只读复核不依赖在线窗口，也没有发送参数。
    pub(super) fn collect(&self, job: &A::Job, first_issue: bool) -> Result<A::Output> {
        self.0.describe()?;
        if first_issue {
            self.0.probe()?;
        }
        self.0.collect(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::cell::RefCell;
    #[derive(Default)]
    struct TestAdapter(RefCell<Vec<&'static str>>, Cell<bool>, Cell<bool>);
    impl ExecutionAdapter for TestAdapter {
        type Job = String;
        type Reply = bool;
        type Output = String;
        fn describe(&self) -> Result<()> {
            self.0.borrow_mut().push("describe");
            Ok(())
        }
        fn probe(&self) -> Result<()> {
            self.0.borrow_mut().push("probe");
            Ok(())
        }
        fn validate(&self, op: &str) -> Result<String> {
            self.0.borrow_mut().push("validate");
            ensure!(op == "controlled", "invalid");
            Ok(op.into())
        }
        fn submit(&self, _: &String, send: impl FnOnce() -> Result<bool>) -> Result<bool> {
            self.0.borrow_mut().push("submit");
            send()
        }
        fn status(&self, job: &String, query: impl FnOnce() -> Result<bool>) -> Result<bool> {
            self.0.borrow_mut().push("status");
            self.1.set(false);
            ensure!(job == "controlled", "other job");
            self.1.set(query()?);
            Ok(self.1.get())
        }
        fn cancel(
            &self,
            job: &String,
            task: u64,
            send: impl FnOnce() -> Result<bool>,
        ) -> Result<bool> {
            self.0.borrow_mut().push("cancel");
            ensure!(
                job == "controlled" && task == 1 && !self.2.get(),
                "wrong task or already cancelled"
            );
            self.2.set(send()?);
            Ok(self.2.get())
        }
        fn collect(&self, job: &String) -> Result<String> {
            self.0.borrow_mut().push("collect");
            ensure!(
                job == "controlled" && self.1.get() && !self.2.get(),
                "not accepted"
            );
            Ok(job.clone())
        }
    }
    #[test]
    fn both_adapters_share_all_seven_lifecycle_calls() {
        let a = TestAdapter::default();
        let d = Dispatcher(&a);
        let job = "controlled".to_owned();
        d.launch(&job, || Ok(true)).unwrap();
        assert!(d.collect(&job, true).is_err());
        assert!(d.status(&job, || anyhow::bail!("lost")).is_err());
        assert!(d.collect(&job, true).is_err());
        assert!(d.status(&job, || Ok(true)).unwrap());
        assert_eq!(d.collect(&job, true).unwrap(), job);
        assert_eq!(a.0.borrow().iter().filter(|s| **s == "submit").count(), 1);
        a.0.take();
        d.collect(&job, false).unwrap();
        assert_eq!(a.0.take(), ["describe", "collect"]);
        let b = TestAdapter::default();
        let d = Dispatcher(&b);
        d.launch(&job, || Ok(true)).unwrap();
        assert!(!d.status(&job, || Ok(false)).unwrap());
        assert!(d.cancel(&job, 0, || panic!("bad task")).is_err());
        assert!(d.cancel(&job, 1, || Ok(true)).unwrap());
        assert!(d.cancel(&job, 1, || panic!("repeat")).is_err());
        assert!(d.collect(&job, true).is_err());
        let calls = b.0.take();
        for name in [
            "describe", "probe", "validate", "submit", "status", "cancel", "collect",
        ] {
            assert!(calls.contains(&name));
        }
    }
    #[test]
    fn generic_launch_validates_before_dispatch_and_does_not_grant_manifest_execution() {
        let test = TestAdapter::default();
        assert!(Dispatcher(&test)
            .launch("invalid", || panic!("invalid request executed"))
            .is_err());
        assert_eq!(test.0.take(), ["describe", "probe", "validate"]);
        assert!(Dispatcher(&test).launch("controlled", || Ok(true)).unwrap());
        assert_eq!(test.0.take(), ["describe", "probe", "validate", "submit"]);
        assert!(capability(
            "ExampleLab/sample",
            "file:geometry.step.v1",
            "file:mesh.msh.single_hex8.v1"
        )
        .is_err());
        assert!(capability(
            "TF-QFLUX/solve.gui",
            "file:mesh.cgns.single_hex8_m.v2",
            "session:qflux.verified.v1"
        )
        .is_err());
    }
}
