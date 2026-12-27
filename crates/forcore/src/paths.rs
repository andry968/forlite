//! Platform data/config paths shared by CLI, server, and desktop wrapper.

use std::path::{Path, PathBuf};

/// User home directory (Unix `$HOME`, Windows `%USERPROFILE%`).
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE") {
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
        let drive = std::env::var_os("HOMEDRIVE");
        let path = std::env::var_os("HOMEPATH");
        if let (Some(d), Some(p)) = (drive, path) {
            let mut s = d;
            s.push(p);
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
    }
}

/// Application data root: Unix `$XDG_DATA_HOME` or `~/.local/share`;
/// Windows `%LOCALAPPDATA%` (then `%APPDATA%`, then `~\\AppData\\Local`).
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
        if let Some(h) = home_dir() {
            return h.join("AppData").join("Local");
        }
        PathBuf::from(".")
    }
    #[cfg(not(windows))]
    {
        if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
            if !x.is_empty() {
                return PathBuf::from(x);
            }
        }
        if let Some(h) = home_dir() {
            return h.join(".local").join("share");
        }
        PathBuf::from(".")
    }
}

pub fn default_cases_dir() -> PathBuf {
    data_root().join("forlite").join("cases")
}

/// Default MCP state file: Unix `~/.forlite/active.json`,
/// Windows `%LOCALAPPDATA%\\forlite\\active.json`.
pub fn default_state_file() -> PathBuf {
    #[cfg(windows)]
    {
        data_root().join("forlite").join("active.json")
    }
    #[cfg(not(windows))]
    {
        if let Some(h) = home_dir() {
            return h.join(".forlite").join("active.json");
        }
        std::env::temp_dir().join("forlite").join("active.json")
    }
}

/// Strip the Windows verbatim prefix (`\\?\\C:\\...`, `\\?\\UNC\\...`) from a
/// canonicalized path so UI output and containment checks use normal paths.
pub fn clean_canonical(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
        path
    }
    #[cfg(not(windows))]
    {
        path
    }
}

/// True when a path is a filesystem root (`/`, `C:\`, UNC share root).
pub fn is_root(path: &Path) -> bool {
    path.parent().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_detection() {
        assert!(is_root(Path::new("/")));
        #[cfg(windows)]
        {
            assert!(is_root(Path::new(r"C:\")));
            assert!(!is_root(Path::new(r"C:\Users")));
        }
        #[cfg(not(windows))]
        assert!(!is_root(Path::new("/tmp")));
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_clean_and_root() {
        assert!(is_root(Path::new(r"C:\")));
        assert!(!is_root(Path::new(r"C:\Users")));
        assert_eq!(
            clean_canonical(PathBuf::from(r"\\?\C:\Cases")),
            PathBuf::from(r"C:\Cases")
        );
        assert_eq!(
            clean_canonical(PathBuf::from(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\server\share")
        );
    }
}
