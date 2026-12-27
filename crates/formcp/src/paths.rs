//! Platform paths for the MCP bridge (must match the server defaults).

use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE") {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
        let drive = std::env::var_os("HOMEDRIVE");
        let path = std::env::var_os("HOMEPATH");
        if let (Some(d), Some(p)) = (drive, path) {
            let mut s = d;
            s.push(p);
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
        PathBuf::from(".")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

pub fn data_root() -> PathBuf {
    #[cfg(windows)]
    {
        for key in ["LOCALAPPDATA", "APPDATA"] {
            if let Some(v) = std::env::var_os(key) {
                if !v.is_empty() {
                    return PathBuf::from(v);
                }
            }
        }
        home_dir().join("AppData").join("Local")
    }
    #[cfg(not(windows))]
    {
        if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
            if !x.is_empty() {
                return PathBuf::from(x);
            }
        }
        home_dir().join(".local").join("share")
    }
}

pub fn default_state_file() -> PathBuf {
    #[cfg(windows)]
    {
        data_root().join("forlite").join("active.json")
    }
    #[cfg(not(windows))]
    {
        home_dir().join(".forlite").join("active.json")
    }
}
