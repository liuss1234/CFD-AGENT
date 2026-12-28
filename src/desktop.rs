//! Desktop-only defaults. Never import configuration from the download directory.
use std::{env, path::PathBuf};

pub(crate) fn prepare() {
    // Run before eframe, the model client or any worker thread exists.
    if let Some(local) = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        let home = local.join("CFD-Agent").join("Local09");
        let profile = home.join("Profile");
        if profile.join("QFluxAgent/config.json").is_file() {
            if let Some(roaming) = env::var_os("APPDATA") {
                let python = PathBuf::from(roaming).join("Python");
                if python.is_dir() && env::var_os("PYTHONUSERBASE").is_none() {
                    env::set_var("PYTHONUSERBASE", python);
                }
            }
            env::set_var("APPDATA", profile);
            if let Ok(bytes) = std::fs::read(home.join("paths.json")) {
                if let Ok(paths) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    for key in [
                        "QAGENT_FLOW_PYTHON",
                        "QAGENT_FREECAD_BIN",
                        "QAGENT_QFLUX_HOME",
                        "QAGENT_STAR_HOME",
                        "QAGENT_FAN_PYTHON",
                        "QAGENT_FAN_REFERENCE",
                        "QAGENT_FAN_RESULT",
                        "QAGENT_EXPERIENCE_DIR",
                        "QAGENT_OPEN_MISSION",
                    ] {
                        if let Some(path) = paths[key].as_str().map(PathBuf::from) {
                            if env::var_os(key).is_none() && path.is_absolute() && path.exists() {
                                env::set_var(key, path);
                            }
                        }
                    }
                }
            }
        }
    }
    if env::var_os("QAGENT_EXPERIENCE_DIR").is_none() {
        if let Some(dir) = crate::config::Config::path()
            .parent()
            .filter(|p| p.is_absolute())
        {
            env::set_var("QAGENT_EXPERIENCE_DIR", dir.join("experience"));
        }
    }
}
