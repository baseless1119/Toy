use super::*;
use crate::test_support::Project;

fn configured(
    settings: &Settings,
    env: Option<&std::path::Path>,
) -> Result<AnthropicClient, String> {
    configure_transport(
        AnthropicClient::from_auth(AuthSource::None),
        settings,
        env.map(|p| p.as_os_str().to_owned()),
    )
}
fn ca(project: &Project) -> std::path::PathBuf {
    let path = project.0.join("证书.pem");
    std::fs::write(
        &path,
        include_bytes!("../../feishu-bridge/src/ws/fixtures/root.pem"),
    )
    .unwrap();
    path
}
#[test]
fn explicit_ca_overrides_environment_and_empty_field_preserves_compatibility() {
    let project = Project::new();
    let valid = ca(&project);
    let missing = project.0.join("missing.pem");
    let mut settings = Settings {
        ca_cert_path: valid.display().to_string(),
        no_proxy: true,
        ..Settings::default()
    };
    assert!(configured(&settings, Some(&missing)).is_ok());
    settings.ca_cert_path.clear();
    assert!(configured(&settings, Some(&valid)).is_ok());
    assert!(configured(&settings, Some(&missing)).is_err());
    assert!(configured(&settings, None).is_ok());
}
#[test]
fn explicit_ca_failure_never_falls_back_to_valid_environment_ca() {
    let project = Project::new();
    let valid = ca(&project);
    let explicit = project.0.join("explicit.pem");
    let settings = Settings {
        ca_cert_path: explicit.display().to_string(),
        ..Settings::default()
    };
    assert!(configured(&settings, Some(&valid))
        .unwrap_err()
        .contains("CA 证书"));
    for content in [
        b"".as_slice(),
        b"not PEM",
        b"-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----",
    ] {
        std::fs::write(&explicit, content).unwrap();
        assert!(configured(&settings, Some(&valid)).is_err());
    }
}
#[test]
fn ca_and_insecure_tls_are_rejected_for_explicit_and_environment_paths() {
    let project = Project::new();
    let valid = ca(&project);
    let mut settings = Settings {
        ca_cert_path: valid.display().to_string(),
        accept_invalid_certs: true,
        ..Settings::default()
    };
    assert!(configured(&settings, None)
        .unwrap_err()
        .contains("必须关闭"));
    settings.ca_cert_path.clear();
    assert!(configured(&settings, Some(&valid))
        .unwrap_err()
        .contains("必须关闭"));
}
