//! Windows PE 资源：将应用图标嵌入 EXE，供资源管理器、任务栏快捷方式读取。

fn main() {
    println!("cargo:rerun-if-changed=assets/Agent.ico");

    // 使用目标平台判断，兼容从非 Windows 主机交叉编译时的 Cargo 构建脚本。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winres::WindowsResource::new();
        resources.set_icon("assets/Agent.ico");
        resources
            .compile()
            .expect("无法把 assets/Agent.ico 编译进 Windows EXE 资源");
    }
}
