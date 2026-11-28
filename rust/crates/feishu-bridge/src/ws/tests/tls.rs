use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio_rustls::TlsAcceptor;

use super::*;
use crate::test_support::Project;

const PROBE: &str = "TOY_FEISHU_TLS_PROBE";
const EXACT: &str = "ws::tests::tls::native_tls_probe";

fn server_config() -> rustls::ServerConfig {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(
                include_bytes!("../fixtures/server.der").to_vec(),
            )],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                include_bytes!("../fixtures/server-key.der").to_vec(),
            )),
        )
        .expect("test-only server certificate")
}

async fn tls_server(listener: TcpListener, trusted: bool) {
    let (tcp, _) = listener.accept().await.expect("TLS accept");
    let tls = TlsAcceptor::from(Arc::new(server_config()))
        .accept(tcp)
        .await;
    if !trusted {
        assert!(tls.is_err(), "untrusted/name-mismatched handshake accepted");
        return;
    }
    let mut socket = accept_async(tls.expect("trusted TLS handshake"))
        .await
        .expect("TLS upgrade");
    socket
        .send(Message::Binary(event_frame().encode_to_vec().into()))
        .await
        .expect("TLS event");
    // ACK and the immediate heartbeat can arrive in either order. Drain both
    // before closing, rather than racing a close against the client's first tick.
    let (mut acknowledged, mut heartbeat) = (false, false);
    while !(acknowledged && heartbeat) {
        let Message::Binary(bytes) = socket
            .next()
            .await
            .expect("TLS response")
            .expect("TLS frame")
        else {
            panic!("expected binary response");
        };
        let frame = Frame::decode(bytes).expect("protobuf response");
        assert_eq!(frame.service, 345);
        match frame.method {
            0 => {
                assert!(!heartbeat, "duplicate TLS heartbeat");
                assert_eq!(header_value(&frame, "type").as_deref(), Some("ping"));
                heartbeat = true;
            }
            1 => {
                assert!(!acknowledged, "duplicate TLS ACK");
                assert_eq!(frame.seq_id, 42);
                acknowledged = true;
            }
            other => panic!("unexpected TLS frame method {other}"),
        }
    }
    socket.close(None).await.expect("TLS close");
    assert!(matches!(
        socket.next().await,
        Some(Ok(Message::Close(_))) | None
    ));
    socket
        .into_inner()
        .shutdown()
        .await
        .expect("TLS close_notify");
}

#[tokio::test]
async fn native_tls_probe() {
    let Ok(case) = std::env::var(PROBE) else {
        return;
    };
    Box::pin(tokio::time::timeout(Duration::from_secs(10), async {
        if matches!(case.as_str(), "missing" | "empty" | "partial") {
            assert!(
                native_tls_config().is_err(),
                "root-loading error silently accepted"
            );
            let result = run_connection(
                Connection {
                    url: "wss://127.0.0.1:9/".into(),
                    ping_interval: Duration::from_secs(90),
                },
                Arc::new(|_| panic!("unexpected dispatch")),
            )
            .await;
            assert!(result
                .expect_err("root error")
                .starts_with("加载本机证书失败"));
            return;
        }
        assert!(matches!(
            case.as_str(),
            "trusted" | "untrusted" | "hostname"
        ));
        let trusted = case == "trusted";
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind TLS");
        let port = listener.local_addr().expect("TLS address").port();
        let hostname = if case == "hostname" {
            "127.0.0.1"
        } else {
            "localhost"
        };
        let count = Arc::new(AtomicUsize::new(0));
        let callback_count = count.clone();
        let client = run_connection(
            Connection {
                url: format!("wss://{hostname}:{port}/?service_id=345"),
                ping_interval: Duration::from_secs(90),
            },
            Arc::new(move |_| {
                callback_count.fetch_add(1, Ordering::Relaxed);
            }),
        );
        let (result, ()) = tokio::join!(client, tls_server(listener, trusted));
        let error = result.expect_err("closed or rejected TLS connection");
        if trusted {
            assert!(error.contains("关闭"), "{error}");
            assert_eq!(count.load(Ordering::Relaxed), 1);
        } else {
            assert!(error.starts_with("连接长连接失败"), "{error}");
            assert_eq!(count.load(Ordering::Relaxed), 0);
        }
    }))
    .await
    .expect("bounded native TLS probe");
}

async fn run_probe(case: &str, project: &Project) {
    let root = project.0.join("roots.pem");
    let contents: &[u8] = match case {
        "untrusted" => include_bytes!("../fixtures/untrusted-root.pem"),
        "empty" => b"",
        _ => include_bytes!("../fixtures/root.pem"),
    };
    let mut contents = contents.to_vec();
    if case == "partial" {
        contents
            .extend_from_slice(b"\n-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n");
    }
    if case != "missing" {
        std::fs::write(&root, contents).expect("test root file");
    }
    let directory = project.0.join("empty-roots");
    std::fs::create_dir(&directory).expect("empty native roots directory");
    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", EXACT, "--nocapture"])
        .env(PROBE, case)
        .env("SSL_CERT_FILE", root)
        .env("SSL_CERT_DIR", directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("isolated TLS probe");
    let mut stdout = child.stdout.take().expect("stdout");
    let mut stderr = child.stderr.take().expect("stderr");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(
            child.wait(),
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err)
        )
    })
    .await;
    let result = match result {
        Ok(result) => result.expect("probe wait/drain"),
        Err(error) => {
            let _ = child.start_kill();
            child.wait().await.expect("reap timed-out probe");
            panic!(
                "TLS probe {case} timed out: {error}; fixture {}",
                project.0.display()
            );
        }
    };
    let out = String::from_utf8(out).expect("UTF-8 stdout");
    let err = String::from_utf8(err).expect("UTF-8 stderr");
    assert!(result.0.success(), "TLS probe {case}: {out}\n{err}");
    assert!(
        out.contains("1 passed; 0 failed"),
        "exact probe did not run: {out}"
    );
    assert!(
        out.contains(&format!("{EXACT} ... ok")),
        "wrong probe: {out}"
    );
}

#[tokio::test]
async fn native_roots_trust_name_and_loading_failures_are_isolated() {
    let before = [
        std::env::var_os("SSL_CERT_FILE"),
        std::env::var_os("SSL_CERT_DIR"),
        std::env::var_os(PROBE),
    ];
    for case in [
        "trusted",
        "untrusted",
        "hostname",
        "missing",
        "empty",
        "partial",
    ] {
        run_probe(case, &Project::new()).await;
    }
    assert!(
        before
            == [
                std::env::var_os("SSL_CERT_FILE"),
                std::env::var_os("SSL_CERT_DIR"),
                std::env::var_os(PROBE)
            ],
        "parent TLS environment changed"
    );
}
