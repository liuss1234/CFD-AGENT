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

/// 同步调度边界只知道生命周期，不拼接软件命令，也不持有未经用户确认的工作台草稿。
pub(super) fn launch<A: ExecutionAdapter>(
    adapter: &A,
    op: &str,
    send: impl FnOnce() -> Result<A::Reply>,
) -> Result<A::Reply> {
    adapter.describe()?;
    adapter.probe()?;
    let job = adapter.validate(op)?;
    adapter.submit(&job, send)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    struct TestAdapter(RefCell<Vec<&'static str>>);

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
        fn status(&self, _: &String, query: impl FnOnce() -> Result<bool>) -> Result<bool> {
            query()
        }
        fn cancel(&self, _: &String, _: u64, send: impl FnOnce() -> Result<bool>) -> Result<bool> {
            send()
        }
        fn collect(&self, job: &String) -> Result<String> {
            Ok(job.clone())
        }
    }
    #[test]
    fn generic_launch_validates_before_dispatch_and_does_not_grant_manifest_execution() {
        let test = TestAdapter(RefCell::new(vec![]));
        assert!(launch(&test, "invalid", || panic!("invalid request executed")).is_err());
        assert_eq!(test.0.take(), ["describe", "probe", "validate"]);
        assert!(launch(&test, "controlled", || Ok(true)).unwrap());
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
