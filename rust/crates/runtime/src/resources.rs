use std::fs;
use std::path::{Path, PathBuf};

mod skills;
pub use skills::{ResourceDiagnostic, ResourceDiagnosticCode, SkillIndex, TRUSTED_SKILL_ROOTS_ENV};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResourceKind {
    Skill,
    Extension,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResourceOrigin {
    Project,
    User,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceDescriptor {
    pub name: String,
    pub description: Option<String>,
    pub kind: ResourceKind,
    pub origin: ResourceOrigin,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ResourceLoader {
    roots: Vec<(PathBuf, ResourceOrigin)>,
}

impl ResourceLoader {
    #[must_use]
    pub fn new(project_root: impl Into<PathBuf>) -> Self {
        Self {
            roots: vec![(project_root.into(), ResourceOrigin::Project)],
        }
    }

    #[must_use]
    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.roots.push((root.into(), ResourceOrigin::Project));
        self
    }

    #[must_use]
    pub fn with_user_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.roots.push((root.into(), ResourceOrigin::User));
        self
    }

    #[must_use]
    pub fn discover(&self) -> Vec<ResourceDescriptor> {
        let mut resources = Vec::new();
        for (root, origin) in &self.roots {
            discover_kind(root, ResourceKind::Skill, *origin, &mut resources);
            discover_kind(root, ResourceKind::Extension, *origin, &mut resources);
        }
        resources.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then(left.kind.cmp(&right.kind))
                .then(left.origin.cmp(&right.origin))
                .then(left.path.cmp(&right.path))
        });
        // Project resources shadow user resources with the same logical name.
        resources.dedup_by(|left, right| left.name == right.name && left.kind == right.kind);
        resources
    }

    pub fn load(&self, descriptor: &ResourceDescriptor) -> std::io::Result<String> {
        fs::read_to_string(&descriptor.path)
    }

    /// Loads a resource only when the host has granted project/user trust.
    pub fn load_trusted(
        &self,
        descriptor: &ResourceDescriptor,
        trusted: bool,
    ) -> std::io::Result<String> {
        if descriptor.origin == ResourceOrigin::User && !trusted {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "user resource requires explicit trust",
            ));
        }
        self.load(descriptor)
    }

    /// Legacy full-body rendering. New hosts use `skill_index` instead; this
    /// compatibility API does not implement progressive disclosure or root trust.
    /// Extensions are intentionally excluded from prompt injection.
    pub fn render_skills_prompt(&self, trusted: bool) -> std::io::Result<String> {
        let mut sections = Vec::new();
        for descriptor in self
            .discover()
            .into_iter()
            .filter(|resource| resource.kind == ResourceKind::Skill)
        {
            let content = self.load_trusted(&descriptor, trusted)?;
            sections.push(format!("## Skill: {}\n{}", descriptor.name, content));
        }
        Ok(sections.join("\n\n"))
    }
}

fn discover_kind(
    root: &Path,
    kind: ResourceKind,
    origin: ResourceOrigin,
    output: &mut Vec<ResourceDescriptor>,
) {
    let directory = root.join(".toy").join(match kind {
        ResourceKind::Skill => "skills",
        ResourceKind::Extension => "extensions",
    });
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|value| value.to_str()) != Some("md") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        output.push(ResourceDescriptor {
            name: name.to_string(),
            description: None,
            kind,
            origin,
            path,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{ResourceKind, ResourceLoader, ResourceOrigin};

    #[test]
    fn renders_skills_but_not_extensions() {
        let root = std::env::temp_dir().join(format!("toy-skill-prompt-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".toy/skills")).expect("skills");
        std::fs::create_dir_all(root.join(".toy/extensions")).expect("extensions");
        std::fs::write(root.join(".toy/skills/review.md"), "review").expect("skill");
        std::fs::write(root.join(".toy/extensions/logger.md"), "logger").expect("extension");
        let prompt = ResourceLoader::new(&root)
            .render_skills_prompt(false)
            .expect("prompt");
        assert!(prompt.contains("Skill: review"));
        assert!(!prompt.contains("logger"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn untrusted_user_resources_are_not_loaded() {
        let root = std::env::temp_dir().join(format!("toy-user-resource-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".toy/skills")).expect("root");
        std::fs::write(root.join(".toy/skills/user.md"), "user").expect("resource");
        let loader = ResourceLoader::new(std::env::temp_dir()).with_user_root(&root);
        let descriptor = loader
            .discover()
            .into_iter()
            .find(|resource| resource.name == "user")
            .expect("descriptor");
        assert_eq!(
            loader
                .load_trusted(&descriptor, false)
                .expect_err("trust")
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            loader.load_trusted(&descriptor, true).expect("trusted"),
            "user"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn project_resources_shadow_user_resources() {
        let base = std::env::temp_dir().join(format!("toy-resources-{}", std::process::id()));
        let project = base.join("project");
        let user = base.join("user");
        std::fs::create_dir_all(project.join(".toy/skills")).expect("project");
        std::fs::create_dir_all(user.join(".toy/skills")).expect("user");
        std::fs::write(project.join(".toy/skills/review.md"), "project").expect("project file");
        std::fs::write(user.join(".toy/skills/review.md"), "user").expect("user file");
        let resources = ResourceLoader::new(&project)
            .with_user_root(&user)
            .discover();
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].origin, ResourceOrigin::Project);
        assert_eq!(resources[0].kind, ResourceKind::Skill);
        assert_eq!(
            std::fs::read_to_string(&resources[0].path).expect("load"),
            "project"
        );
        let _ = std::fs::remove_dir_all(base);
    }
}
