use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionSpec {
    pub name: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub entrypoint: Option<String>,
    #[serde(skip)]
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct ExtensionRegistry {
    specs: Vec<ExtensionSpec>,
}

impl ExtensionRegistry {
    /// Calling this legacy convenience method is an explicit trust decision.
    /// Hosts handling untrusted projects must use `discover_with_trust`.
    pub fn discover(root: &Path) -> std::io::Result<Self> {
        Self::discover_with_trust(root, true)
    }

    pub fn discover_with_trust(root: &Path, trusted: bool) -> std::io::Result<Self> {
        if !trusted {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "extensions require explicit project trust",
            ));
        }
        let directory = root.join(".toy").join("extensions");
        let mut specs = Vec::new();
        if !directory.is_dir() {
            return Ok(Self { specs });
        }
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            let mut spec: ExtensionSpec = serde_json::from_str(&fs::read_to_string(&path)?)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            validate_spec(&spec)?;
            spec.path = path;
            specs.push(spec);
        }
        specs.sort_by(|left, right| left.name.cmp(&right.name));
        if specs.windows(2).any(|pair| pair[0].name == pair[1].name) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "duplicate extension name",
            ));
        }
        Ok(Self { specs })
    }

    #[must_use]
    pub fn specs(&self) -> &[ExtensionSpec] {
        &self.specs
    }

    #[must_use]
    pub fn tool_names(&self) -> Vec<&str> {
        self.specs
            .iter()
            .flat_map(|spec| spec.tools.iter().map(String::as_str))
            .collect()
    }

    #[must_use]
    pub fn event_names(&self) -> Vec<&str> {
        self.specs
            .iter()
            .flat_map(|spec| spec.events.iter().map(String::as_str))
            .collect()
    }
}

fn validate_spec(spec: &ExtensionSpec) -> std::io::Result<()> {
    if spec.name.contains("__")
        || std::iter::once(&spec.name)
            .chain(spec.tools.iter())
            .chain(spec.events.iter())
            .any(|name| {
                name.trim().is_empty()
                    || name.chars().any(|character| {
                        !(character.is_ascii_alphanumeric() || "_-".contains(character))
                    })
            })
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "extension names must use non-empty ASCII identifiers",
        ));
    }
    for names in [&spec.tools, &spec.events] {
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        if unique.len() != names.len() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "duplicate extension declaration",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ExtensionRegistry;

    #[test]
    fn rejects_untrusted_extensions() {
        let root = std::env::temp_dir().join(format!("toy-extension-trust-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".toy/extensions")).expect("extensions");
        assert_eq!(
            ExtensionRegistry::discover_with_trust(&root, false)
                .expect_err("trust")
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn discovers_extension_tools_and_events() {
        let root = std::env::temp_dir().join(format!("toy-extension-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".toy/extensions")).expect("extensions");
        std::fs::write(
            root.join(".toy/extensions/audit.json"),
            r#"{"name":"audit","tools":["audit_log"],"events":["agent_end"]}"#,
        )
        .expect("manifest");
        let registry = ExtensionRegistry::discover(&root).expect("discover");
        assert_eq!(registry.tool_names(), vec!["audit_log"]);
        assert_eq!(registry.event_names(), vec!["agent_end"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
