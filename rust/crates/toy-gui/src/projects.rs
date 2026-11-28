//! User-facing paths are separate from canonical worker/cache identities.
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(crate) struct ProjectWorkspace {
    pub(crate) root: PathBuf,
    pub(crate) sessions: Vec<runtime::SessionSummary>,
    pub(crate) error: Option<String>,
}

impl ProjectWorkspace {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            sessions: Vec::new(),
            error: None,
        }
    }
}

pub(crate) fn display_path(path: &Path) -> String {
    readable_path(&path.to_string_lossy())
}

pub(crate) fn readable_path(path: &str) -> String {
    if let Some(network) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{network}")
    } else if let Some(local) = path.strip_prefix(r"\\?\") {
        // Only simplify drive paths. Other Windows device paths keep their meaning.
        if local.as_bytes().get(1) == Some(&b':') {
            local.to_string()
        } else {
            path.to_string()
        }
    } else {
        path.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_paths_preserve_network_roots_and_non_windows_paths() {
        assert_eq!(readable_path(r"\\?\D:\项目\app"), r"D:\项目\app");
        assert_eq!(
            readable_path(r"\\?\UNC\server\share\app"),
            r"\\server\share\app"
        );
        assert_eq!(readable_path(r"\\server\share"), r"\\server\share");
        assert_eq!(readable_path("/home/me/project"), "/home/me/project");
        assert_eq!(
            readable_path(r"\\?\Volume{device}\"),
            r"\\?\Volume{device}\"
        );
    }
}
