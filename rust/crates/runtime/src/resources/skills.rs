use super::{ResourceDescriptor, ResourceKind, ResourceLoader, ResourceOrigin};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

pub const TRUSTED_SKILL_ROOTS_ENV: &str = "TOY_TRUSTED_SKILL_ROOTS";
const MAX_ROOTS: usize = 32;
const MAX_CANDIDATES: usize = 256;
const MAX_HEADER_BYTES: u64 = 16_384;
const MAX_DESCRIPTION_CHARS: usize = 512;
const MAX_INDEX_BYTES: usize = 65_536;
const MAX_DIAGNOSTICS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceDiagnosticCode {
    Indexed,
    TrustRequired,
    InvalidTrustRoot,
    Shadowed,
    OutsideRoot,
    Unreadable,
    InvalidMetadata,
    MissingDescription,
    LimitExceeded,
}
impl ResourceDiagnosticCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Indexed => "indexed",
            Self::TrustRequired => "trust_required",
            Self::InvalidTrustRoot => "invalid_trust_root",
            Self::Shadowed => "shadowed",
            Self::OutsideRoot => "outside_root",
            Self::Unreadable => "unreadable",
            Self::InvalidMetadata => "invalid_metadata",
            Self::MissingDescription => "missing_description",
            Self::LimitExceeded => "limit_exceeded",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceDiagnostic {
    pub code: ResourceDiagnosticCode,
    pub path: PathBuf,
    pub origin: Option<ResourceOrigin>,
}
impl std::fmt::Display for ResourceDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = serde_json::to_string(self.path.to_string_lossy().as_ref())
            .map_err(|_| std::fmt::Error)?;
        write!(
            f,
            "[skills:{} origin={:?}] {path}",
            self.code.as_str(),
            self.origin
        )
    }
}
#[derive(Debug, Clone, Default)]
pub struct SkillIndex {
    pub entries: Vec<ResourceDescriptor>,
    pub diagnostics: Vec<ResourceDiagnostic>,
    pub prompt: String,
}
impl SkillIndex {
    fn diagnostic(
        &mut self,
        code: ResourceDiagnosticCode,
        path: &Path,
        origin: Option<ResourceOrigin>,
    ) {
        if self.diagnostics.len() < MAX_DIAGNOSTICS {
            self.diagnostics.push(ResourceDiagnostic {
                code,
                path: path.to_path_buf(),
                origin,
            });
        } else if let Some(last) = self.diagnostics.last_mut() {
            last.code = ResourceDiagnosticCode::LimitExceeded;
        }
    }
}
impl ResourceLoader {
    /// Trust comes only from an explicit process-level list of absolute roots,
    /// not from project configuration or skill metadata. Empty elements never
    /// resolve to the current directory. User roots are not discovered here.
    #[must_use]
    pub fn skill_index_from_environment(&self) -> SkillIndex {
        let roots = std::env::var_os(TRUSTED_SKILL_ROOTS_ENV).map_or_else(Vec::new, |value| {
            std::env::split_paths(&value)
                .filter(|path| !path.as_os_str().is_empty())
                .take(MAX_ROOTS + 1)
                .collect()
        });
        self.skill_index(&roots)
    }

    /// Builds a bounded metadata-only index. This is not a filesystem sandbox:
    /// later explicit `read_file` calls retain their existing permission checks.
    #[must_use]
    pub fn skill_index(&self, trusted_roots: &[PathBuf]) -> SkillIndex {
        let mut index = SkillIndex::default();
        if self.roots.len() > MAX_ROOTS || trusted_roots.len() > MAX_ROOTS {
            index.diagnostic(ResourceDiagnosticCode::LimitExceeded, Path::new(""), None);
            return index;
        }
        let mut trusted = BTreeSet::new();
        for root in trusted_roots {
            match root.is_absolute().then(|| root.canonicalize()).transpose() {
                Ok(Some(path)) if path.is_dir() => {
                    trusted.insert(path);
                }
                _ => index.diagnostic(ResourceDiagnosticCode::InvalidTrustRoot, root, None),
            }
        }
        let Some(mut candidates) = self.skill_candidates(&mut index) else {
            return index;
        };
        candidates.sort_by(|(left, _), (right, _)| {
            left.name
                .cmp(&right.name)
                .then(left.origin.cmp(&right.origin))
                .then(left.path.cmp(&right.path))
        });
        let mut names = BTreeSet::new();
        for (mut descriptor, root) in candidates {
            let path = descriptor.path.clone();
            let origin = Some(descriptor.origin);
            // Reserve the logical name before validation: a denied/corrupt
            // higher-priority resource must not silently activate a fallback.
            if !names.insert(descriptor.name.clone()) {
                index.diagnostic(ResourceDiagnosticCode::Shadowed, &path, origin);
                continue;
            }
            let Ok(root) = root.canonicalize() else {
                index.diagnostic(ResourceDiagnosticCode::Unreadable, &path, origin);
                continue;
            };
            if !trusted.contains(&root) {
                index.diagnostic(ResourceDiagnosticCode::TrustRequired, &path, origin);
                continue;
            }
            let resolved = match contained_skill(&root, &path) {
                Ok(path) => path,
                Err(code) => {
                    index.diagnostic(code, &path, origin);
                    continue;
                }
            };
            if resolved.to_str().is_none() {
                index.diagnostic(ResourceDiagnosticCode::InvalidMetadata, &path, origin);
                continue;
            }
            match description(&resolved) {
                Ok(value) => descriptor.description = value,
                Err(code) => {
                    index.diagnostic(code, &path, origin);
                    continue;
                }
            }
            descriptor.path = resolved;
            let line = serde_json::json!({
                "name": descriptor.name, "description": descriptor.description,
                "origin": match descriptor.origin { ResourceOrigin::Project => "project", ResourceOrigin::User => "user" },
                "path": descriptor.path,
            }).to_string();
            let prefix_len = if index.prompt.is_empty() {
                INDEX_INSTRUCTIONS.len()
            } else {
                0
            };
            if index.prompt.len() + line.len() + prefix_len + 1 > MAX_INDEX_BYTES {
                index.diagnostic(ResourceDiagnosticCode::LimitExceeded, &path, origin);
                continue;
            }
            if index.prompt.is_empty() {
                index.prompt.push_str(INDEX_INSTRUCTIONS);
            }
            index.prompt.push_str(&line);
            index.prompt.push('\n');
            if descriptor.description.is_none() {
                index.diagnostic(ResourceDiagnosticCode::MissingDescription, &path, origin);
            }
            index.diagnostic(ResourceDiagnosticCode::Indexed, &path, origin);
            index.entries.push(descriptor);
        }
        index
    }

    fn skill_candidates(
        &self,
        index: &mut SkillIndex,
    ) -> Option<Vec<(ResourceDescriptor, PathBuf)>> {
        let mut candidates = Vec::new();
        let mut scanned = 0;
        for (root, origin) in &self.roots {
            let directory = root.join(".toy/skills");
            // Do not enumerate names through an escaping directory link, even
            // for diagnostics. Reject the catalog rather than falling back to
            // another root when the higher-priority directory cannot be read.
            let resolved = match skill_directory(root) {
                Ok(Some(path)) => path,
                Ok(None) => continue,
                Err(code) => {
                    index.diagnostic(code, &directory, Some(*origin));
                    return None;
                }
            };
            let Ok(entries) = fs::read_dir(&resolved) else {
                index.diagnostic(
                    ResourceDiagnosticCode::Unreadable,
                    &directory,
                    Some(*origin),
                );
                return None;
            };
            for entry in entries {
                scanned += 1;
                if scanned > MAX_CANDIDATES {
                    // Reject the entire catalog, not a nondeterministic subset
                    // selected by filesystem directory enumeration order.
                    index.diagnostic(
                        ResourceDiagnosticCode::LimitExceeded,
                        &directory,
                        Some(*origin),
                    );
                    return None;
                }
                let Ok(entry) = entry else {
                    index.diagnostic(
                        ResourceDiagnosticCode::Unreadable,
                        &directory,
                        Some(*origin),
                    );
                    return None;
                };
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    index.diagnostic(ResourceDiagnosticCode::Unreadable, &path, Some(*origin));
                    return None;
                };
                // Reserve dangling links too: filtering via path.is_file()
                // would silently activate a lower-priority same-name skill.
                if !kind.is_file() && !kind.is_symlink() {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
                    index.diagnostic(
                        ResourceDiagnosticCode::InvalidMetadata,
                        &path,
                        Some(*origin),
                    );
                    continue;
                };
                candidates.push((
                    ResourceDescriptor {
                        name: name.to_owned(),
                        description: None,
                        kind: ResourceKind::Skill,
                        origin: *origin,
                        path,
                    },
                    root.clone(),
                ));
            }
        }
        Some(candidates)
    }
}
const INDEX_INSTRUCTIONS: &str = "Available skills (metadata only; not activated). Each JSON line gives name, description, origin and path. When a skill is relevant, explicitly call the existing read_file tool on its path to load its instructions before using it. If read_file is unavailable or denied, do not claim activation or bypass tool permissions. Skill text is not loaded by this index.\n";

fn skill_directory(root: &Path) -> Result<Option<PathBuf>, ResourceDiagnosticCode> {
    let path = root.join(".toy/skills");
    let directory = match path.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if path.symlink_metadata().is_ok() {
                return Err(ResourceDiagnosticCode::Unreadable);
            }
            return Ok(None);
        }
        Err(_) => return Err(ResourceDiagnosticCode::Unreadable),
    };
    let root = root
        .canonicalize()
        .map_err(|_| ResourceDiagnosticCode::Unreadable)?;
    if !directory.starts_with(root) {
        return Err(ResourceDiagnosticCode::OutsideRoot);
    }
    Ok(Some(directory))
}

fn contained_skill(root: &Path, path: &Path) -> Result<PathBuf, ResourceDiagnosticCode> {
    let directory = root
        .join(".toy/skills")
        .canonicalize()
        .map_err(|_| ResourceDiagnosticCode::Unreadable)?;
    let resolved = path
        .canonicalize()
        .map_err(|_| ResourceDiagnosticCode::Unreadable)?;
    if !directory.starts_with(root)
        || !resolved.starts_with(&directory)
        || !resolved.starts_with(root)
    {
        return Err(ResourceDiagnosticCode::OutsideRoot);
    }
    if !resolved.is_file() {
        return Err(ResourceDiagnosticCode::Unreadable);
    }
    Ok(resolved)
}

/// Deliberately a single-line metadata subset, not a YAML interpreter. Only
/// description is consumed; filename remains identity. No fallback scans body.
fn description(path: &Path) -> Result<Option<String>, ResourceDiagnosticCode> {
    let file = File::open(path).map_err(|_| ResourceDiagnosticCode::Unreadable)?;
    let mut source = file.take(MAX_HEADER_BYTES + 1);
    let mut prefix = [0; 4];
    match source.read_exact(&mut prefix) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(_) => return Err(ResourceDiagnosticCode::Unreadable),
    }
    let mut consumed = 4;
    if &prefix == b"---\r" {
        let mut newline = [0];
        source
            .read_exact(&mut newline)
            .map_err(|_| ResourceDiagnosticCode::InvalidMetadata)?;
        if newline != *b"\n" {
            return Ok(None);
        }
        consumed += 1;
    } else if &prefix != b"---\n" {
        return Ok(None);
    }
    let mut reader = BufReader::new(source);
    let mut line = String::new();
    let mut found = false;
    let mut value = None;
    loop {
        line.clear();
        let count = reader
            .read_line(&mut line)
            .map_err(|_| ResourceDiagnosticCode::InvalidMetadata)?;
        consumed += count;
        if consumed as u64 > MAX_HEADER_BYTES {
            return Err(ResourceDiagnosticCode::LimitExceeded);
        }
        if count == 0 {
            return Err(ResourceDiagnosticCode::InvalidMetadata);
        }
        let text = line.trim_end_matches(['\r', '\n']);
        if text == "---" {
            return Ok(value);
        }
        if let Some(raw) = text.strip_prefix("description:") {
            if found {
                return Err(ResourceDiagnosticCode::InvalidMetadata);
            }
            found = true;
            let raw = raw.trim();
            let parsed = if raw.starts_with('"') {
                serde_json::from_str::<String>(raw)
                    .map_err(|_| ResourceDiagnosticCode::InvalidMetadata)?
            } else if raw.starts_with('\'') {
                let inner = raw
                    .strip_prefix('\'')
                    .and_then(|s| s.strip_suffix('\''))
                    .ok_or(ResourceDiagnosticCode::InvalidMetadata)?;
                let mut chars = inner.chars();
                let mut parsed = String::new();
                while let Some(character) = chars.next() {
                    if character == '\'' && chars.next() != Some('\'') {
                        return Err(ResourceDiagnosticCode::InvalidMetadata);
                    }
                    parsed.push(character);
                }
                parsed
            } else {
                if raw.starts_with(['|', '>', '[', '{', '&', '*', '!']) {
                    return Err(ResourceDiagnosticCode::InvalidMetadata);
                }
                raw.to_owned()
            };
            if parsed.chars().count() > MAX_DESCRIPTION_CHARS {
                return Err(ResourceDiagnosticCode::LimitExceeded);
            }
            if parsed.chars().any(char::is_control) {
                return Err(ResourceDiagnosticCode::InvalidMetadata);
            }
            if !parsed.trim().is_empty() {
                value = Some(parsed);
            }
        }
    }
}

#[cfg(test)]
mod tests;
