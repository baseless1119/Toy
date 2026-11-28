use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "toy-skill-index-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join(".toy/skills")).unwrap();
        Self(root.canonicalize().unwrap())
    }
    fn skill(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(".toy/skills").join(format!("{name}.md"));
        fs::write(&path, text).unwrap();
        path
    }
    fn index(&self) -> SkillIndex {
        ResourceLoader::new(&self.0).skill_index(std::slice::from_ref(&self.0))
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn has(index: &SkillIndex, code: ResourceDiagnosticCode) -> bool {
    index.diagnostics.iter().any(|d| d.code == code)
}

#[test]
fn trusted_index_has_only_metadata_and_does_not_decode_or_scan_body() {
    let root = Project::new();
    let mut text = b"---\r\nname: cannot-rename\r\ndescription: \"Review \\u4e2d\\u6587\"\r\n---\r\nBODY_SECRET".to_vec();
    text.extend_from_slice(&vec![0xff; 40_000]);
    root.skill("review", text);
    let index = root.index();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].name, "review");
    assert_eq!(index.entries[0].description.as_deref(), Some("Review 中文"));
    assert!(index.prompt.contains("read_file"));
    assert!(!index.prompt.contains("BODY_SECRET"));
    assert!(!index.prompt.contains("cannot-rename"));
    assert!(has(&index, ResourceDiagnosticCode::Indexed));
    let row: serde_json::Value =
        serde_json::from_str(index.prompt.lines().nth(1).unwrap()).unwrap();
    assert_eq!(row["path"], index.entries[0].path.to_str().unwrap());
    assert_eq!(row["origin"], "project");
}
#[test]
fn default_denies_even_metadata_and_project_cannot_self_authorize() {
    let root = Project::new();
    root.skill(
        "review",
        "---\ndescription: DO_NOT_DISCLOSE\ntrusted: true\n---\nBODY",
    );
    fs::write(root.0.join(".toy/settings.json"), r#"{"trusted":true}"#).unwrap();
    let index = ResourceLoader::new(&root.0).skill_index(&[]);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert_eq!(index.prompt, "");
    assert!(has(&index, ResourceDiagnosticCode::TrustRequired));
    assert!(!format!("{:?}", index.diagnostics).contains("DO_NOT_DISCLOSE"));
}
#[test]
fn roots_must_be_absolute_and_match_exactly_not_by_ancestor() {
    let root = Project::new();
    root.skill("review", "---\ndescription: safe\n---\nsecret");
    let loader = ResourceLoader::new(&root.0);
    let index = loader.skill_index(&[PathBuf::new(), PathBuf::from("."), root.0.join("absent")]);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert!(has(&index, ResourceDiagnosticCode::InvalidTrustRoot));
    let index = loader.skill_index(&[root.0.parent().unwrap().to_path_buf()]);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert!(has(&index, ResourceDiagnosticCode::TrustRequired));
}
#[test]
fn legacy_plain_files_get_name_only_without_body_description_fallback() {
    let root = Project::new();
    root.skill("legacy", "description: BODY_NOT_METADATA\nDo things");
    let index = root.index();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].description, None);
    assert!(!index.prompt.contains("BODY_NOT_METADATA"));
    assert!(has(&index, ResourceDiagnosticCode::MissingDescription));
}
#[test]
fn invalid_headers_fail_closed_without_disclosing_body() {
    let root = Project::new();
    for (i, text) in [
        "---\ndescription: x\n",
        "---\ndescription: x\ndescription: y\n---\n",
        "---\ndescription: |\n  multiline\n---\n",
        "---\ndescription: >\n---\n",
        "---\ndescription: [a,b]\n---\n",
        "---\ndescription: &alias\n---\n",
        "---\ndescription: \"broken\n---\n",
        "---\ndescription: \"line\\nfeed\"\n---\n",
        "---\ndescription: 'broken\n---\n",
        "---\ndescription: 'unescaped 'quote'\n---\n",
    ]
    .iter()
    .enumerate()
    {
        root.skill(&format!("invalid-{i}"), text);
    }
    let index = root.index();
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert_eq!(index.diagnostics.len(), 10);
    assert!(index
        .diagnostics
        .iter()
        .all(|d| d.code == ResourceDiagnosticCode::InvalidMetadata));
}
#[test]
fn header_and_description_limits_are_enforced_without_body_size_limit() {
    let root = Project::new();
    root.skill(
        "header",
        format!("---\nignored: {}\n---\n", "x".repeat(16_384)),
    );
    root.skill(
        "description",
        format!("---\ndescription: {}\n---\n", "界".repeat(513)),
    );
    root.skill(
        "valid",
        format!(
            "---\ndescription: {}\n---\n{}",
            "界".repeat(512),
            "body".repeat(50_000)
        ),
    );
    let index = root.index();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].name, "valid");
    assert_eq!(
        index
            .diagnostics
            .iter()
            .filter(|d| d.code == ResourceDiagnosticCode::LimitExceeded)
            .count(),
        2
    );
    assert!(!index.prompt.contains("bodybody"));
}
#[test]
fn conflicts_are_deterministic_and_denied_project_does_not_fallback_to_user() {
    let project = Project::new();
    let user = Project::new();
    project.skill("review", "---\ndescription: project\n---\nPROJECT_BODY");
    user.skill("review", "---\ndescription: user\n---\nUSER_BODY");
    user.skill("unique", "---\ndescription: user unique\n---\nUSER_BODY");
    let loader = ResourceLoader::new(&project.0).with_user_root(&user.0);
    let index = loader.skill_index(std::slice::from_ref(&user.0));
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].name, "unique");
    assert_eq!(index.entries[0].origin, ResourceOrigin::User);
    assert!(has(&index, ResourceDiagnosticCode::Shadowed));
    assert!(has(&index, ResourceDiagnosticCode::TrustRequired));
    let both = loader.skill_index(&[user.0.clone(), project.0.clone()]);
    assert_eq!(both.entries[0].origin, ResourceOrigin::Project);
    assert_eq!(
        both.prompt,
        loader
            .skill_index(&[project.0.clone(), user.0.clone()])
            .prompt
    );
    assert!(!both.prompt.contains("USER_BODY"));
}
#[test]
fn same_origin_conflict_uses_path_order_not_root_registration_order() {
    let a = Project::new();
    let b = Project::new();
    a.skill("review", "---\ndescription: A\n---\n");
    b.skill("review", "---\ndescription: B\n---\n");
    let roots = [a.0.clone(), b.0.clone()];
    let first = ResourceLoader::new(&a.0)
        .with_root(&b.0)
        .skill_index(&roots);
    let second = ResourceLoader::new(&b.0)
        .with_root(&a.0)
        .skill_index(&roots);
    assert_eq!(first.prompt, second.prompt);
    assert!(has(&first, ResourceDiagnosticCode::Shadowed));
}
#[test]
fn catalog_overflow_rejects_entire_index_not_directory_order_subset() {
    let root = Project::new();
    for i in 0..=MAX_CANDIDATES {
        root.skill(&format!("skill-{i}"), "---\ndescription: x\n---\n");
    }
    let index = root.index();
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert_eq!(index.prompt, "");
    assert!(has(&index, ResourceDiagnosticCode::LimitExceeded));
}
#[test]
fn total_index_and_root_count_are_bounded() {
    let root = Project::new();
    for i in 0..100 {
        root.skill(
            &format!("skill-{i}"),
            format!("---\ndescription: {}\n---\n", "界".repeat(512)),
        );
    }
    let index = root.index();
    assert!(index.prompt.len() <= MAX_INDEX_BYTES);
    assert!(index.entries.len() < 100);
    assert!(index.diagnostics.len() <= MAX_DIAGNOSTICS);
    assert!(has(&index, ResourceDiagnosticCode::LimitExceeded));
    let index = ResourceLoader::new(&root.0).skill_index(&vec![root.0.clone(); MAX_ROOTS + 1]);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert!(has(&index, ResourceDiagnosticCode::LimitExceeded));
}
#[test]
fn extensions_are_excluded_and_unicode_paths_remain_json_quoted() {
    let root = Project::new();
    root.skill(
        "中文 name",
        "---\ndescription: 'review: it''s useful'\n---\nSECRET",
    );
    fs::create_dir_all(root.0.join(".toy/extensions")).unwrap();
    fs::write(
        root.0.join(".toy/extensions/extension.md"),
        "EXTENSION_BODY",
    )
    .unwrap();
    let index = root.index();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(
        index.entries[0].description.as_deref(),
        Some("review: it's useful")
    );
    assert!(!index.prompt.contains("EXTENSION_BODY"));
    assert!(!index.prompt.contains("SECRET"));
}
#[test]
fn a_file_cannot_authorize_a_resource_root() {
    let root = Project::new();
    root.skill("review", "---\ndescription: safe\n---\nbody");
    let file = root.0.join("not-a-directory");
    fs::write(&file, "").unwrap();
    let index = ResourceLoader::new(&root.0).skill_index(&[file]);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert!(has(&index, ResourceDiagnosticCode::InvalidTrustRoot));
    assert!(has(&index, ResourceDiagnosticCode::TrustRequired));
}
#[test]
fn corrupt_priority_directory_rejects_catalog_without_user_fallback() {
    let project = Project::new();
    let user = Project::new();
    user.skill("review", "---\ndescription: DO_NOT_FALL_BACK\n---\nbody");
    fs::remove_dir(project.0.join(".toy/skills")).unwrap();
    fs::write(project.0.join(".toy/skills"), "not a directory").unwrap();
    let index = ResourceLoader::new(&project.0)
        .with_user_root(&user.0)
        .skill_index(&[project.0.clone(), user.0.clone()]);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert_eq!(index.prompt, "");
    assert!(has(&index, ResourceDiagnosticCode::Unreadable));
}
#[test]
fn diagnostic_paths_escape_terminal_controls() {
    let diagnostic = ResourceDiagnostic {
        code: ResourceDiagnosticCode::TrustRequired,
        path: PathBuf::from("bad\n\u{1b}[31m.md"),
        origin: Some(ResourceOrigin::Project),
    };
    let rendered = diagnostic.to_string();
    assert!(rendered.contains("skills:trust_required"));
    assert!(rendered.contains("\\n"));
    assert!(rendered.contains("\\u001b"));
    assert!(!rendered.contains('\n'));
    assert!(!rendered.contains('\u{1b}'));
}

fn link_directory(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let result = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }
}
fn unlink_directory(path: &Path) {
    #[cfg(unix)]
    fs::remove_file(path).unwrap();
    #[cfg(windows)]
    fs::remove_dir(path).unwrap();
}
#[test]
fn dangling_links_do_not_restore_lower_priority_skills() {
    let project = Project::new();
    let user = Project::new();
    user.skill("review", "---\ndescription: DO_NOT_FALL_BACK\n---\nbody");
    let target = user.0.join("gone");
    fs::create_dir(&target).unwrap();
    let link = project.0.join(".toy/skills/review.md");
    link_directory(&target, &link);
    fs::remove_dir(&target).unwrap();
    let loader = ResourceLoader::new(&project.0).with_user_root(&user.0);
    let roots = [project.0.clone(), user.0.clone()];
    let index = loader.skill_index(&roots);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert!(has(&index, ResourceDiagnosticCode::Unreadable));
    assert!(has(&index, ResourceDiagnosticCode::Shadowed));
    unlink_directory(&link);
    let directory = project.0.join(".toy/skills");
    fs::remove_dir(&directory).unwrap();
    fs::create_dir(&target).unwrap();
    link_directory(&target, &directory);
    fs::remove_dir(&target).unwrap();
    let index = loader.skill_index(&roots);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert!(has(&index, ResourceDiagnosticCode::Unreadable));
    unlink_directory(&directory);
}
#[test]
fn directory_link_escape_is_rejected_and_root_alias_matches_canonical_grant() {
    let project = Project::new();
    let outside = Project::new();
    outside.skill(
        "outside",
        "---\ndescription: OUTSIDE_METADATA\n---\nOUTSIDE_BODY",
    );
    fs::remove_dir(project.0.join(".toy/skills")).unwrap();
    link_directory(
        &outside.0.join(".toy/skills"),
        &project.0.join(".toy/skills"),
    );
    let index = ResourceLoader::new(&project.0)
        .with_user_root(&outside.0)
        .skill_index(&[project.0.clone(), outside.0.clone()]);
    assert_eq!(index.entries, [] as [ResourceDescriptor; 0]);
    assert_eq!(index.diagnostics.len(), 1);
    assert_eq!(index.diagnostics[0].path, project.0.join(".toy/skills"));
    assert!(has(&index, ResourceDiagnosticCode::OutsideRoot));
    assert!(!index.prompt.contains("OUTSIDE_METADATA"));
    let alias = project.0.join("alias");
    link_directory(&outside.0, &alias);
    let index = ResourceLoader::new(&alias).skill_index(std::slice::from_ref(&outside.0));
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].name, "outside");
    // Remove links explicitly before recursive cleanup, including Windows junctions.
    unlink_directory(&project.0.join(".toy/skills"));
    unlink_directory(&alias);
}
