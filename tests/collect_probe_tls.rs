//! T04 https 探测：本地自签证书服务端，探测方必须接受任意证书。

use std::sync::Arc;
use std::time::Duration;

use pawpulse::collect::probe::probe_once;
use pawpulse::model::{EndpointKind, ProbeKind, ProbeSpec, Scheme, ServiceRef, SinkKind, Target};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

// 仅供测试的自签证书（EC P-256，CN=pawpulse-test），无任何真实用途。
const CERT_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIBZjCCAQygAwIBAgIUNEHCWwlbikcZLlamUFJJ09CHu6UwCgYIKoZIzj0EAwIw
GDEWMBQGA1UEAwwNcGF3cHVsc2UtdGVzdDAgFw0yNjEyMDMyMTMzNDBaGA8yMTI2
MTEwOTIxMzM0MFowGDEWMBQGA1UEAwwNcGF3cHVsc2UtdGVzdDBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABDJC2dR9C8NThP2uGHIayWeYnjAwXMsuPlhYqdcBy7zR
3VH3vrAWXWU65xb7FEDyj0ZVNxZo9eP6xunLKeGQ+TujMjAwMB0GA1UdDgQWBBQb
Or1zLgFVdb5nmDtYXH9fT9XPYjAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMC
A0gAMEUCID/TPUd2WIbnAwJEjVUKOynQ/ZqZt9K7JmXwc98TqiplAiEA/+anmhnu
GBZruJo9nYJG/I+bE9u7daLAA+C2C3Zm/OI=
-----END CERTIFICATE-----
";
const KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgNSKrRlnTQpnIv/aK
ccsmaSKfHxj/Zsd5kbVazaVXmZGhRANCAAQyQtnUfQvDU4T9rhhyGslnmJ4wMFzL
Lj5YWKnXAcu80d1R976wFl1lOucW+xRA8o9GVTcWaPXj+sbpyynhkPk7
-----END PRIVATE KEY-----
";

fn acceptor() -> TlsAcceptor {
    let certs = vec![CertificateDer::from_pem_slice(CERT_PEM.as_bytes()).unwrap()];
    let key = PrivateKeyDer::from_pem_slice(KEY_PEM.as_bytes()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    TlsAcceptor::from(Arc::new(cfg))
}

fn https_target(port: u16) -> Target {
    Target {
        service: ServiceRef::new("mx-space", "mx-server"),
        probe: Some(ProbeSpec::new(ProbeKind::Http {
            port,
            path: "/healthz".into(),
            scheme: Scheme::Https,
        })),
        down_after: Duration::from_secs(90),
        scaled_to_zero: Default::default(),
        sinks: vec![SinkKind::Betterstack],
    }
}

#[tokio::test]
async fn collect_probe_https_accepts_self_signed_cert() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = acceptor();
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(s).await else {
                    return;
                };
                let mut buf = vec![0u8; 4096];
                let n = tls.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let status = if req.starts_with("GET /healthz ")
                    && req
                        .to_ascii_lowercase()
                        .contains("host: mx-server.mx-space.svc")
                {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let _ = tls
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = tls.shutdown().await;
            });
        }
    });

    let r = probe_once(&https_target(addr.port()), EndpointKind::Pod, addr).await;
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.http_status, Some(200));
    let (c, t, total) = (
        r.timings.connect.unwrap(),
        r.timings.ttfb.unwrap(),
        r.timings.total,
    );
    assert!(c <= t && t <= total);
}

#[tokio::test]
async fn collect_probe_https_against_plain_server_fails_cleanly() {
    // 对端是明文 HTTP 服务：握手失败，应返回 ok=false 而不是挂起或 panic。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n")
                .await;
        }
    });
    let r = probe_once(&https_target(addr.port()), EndpointKind::Pod, addr).await;
    assert!(!r.ok);
    assert!(r.error.is_some());
    assert!(r.timings.connect.is_some());
}
