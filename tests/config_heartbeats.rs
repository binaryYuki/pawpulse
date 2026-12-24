//! load_heartbeats 测试。

mod config_heartbeats {

    use std::io::Write;

    use pawpulse::config::load_heartbeats;
    use pawpulse::model::{ServiceRef, SinkKind};

    const FULL: &str = r#"
heartbeats:
  mx-space/mx-server:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/SECRETTOKENAAA
    pulsetic: https://app.pulsetic.com/api/v1/heartbeat/SECRETTOKENBBB
    gatus: https://probe.example.invalid/api/v1/endpoints/pawpulse_mx-space-mx-server/external
  yugabyte/yb-tserver:
    betterstack: https://incidents.betterstack.com/api/v1/heartbeat/SECRETTOKENCCC
metrics:
  betterstack:
    host: s123.eu-nbg-2.betterstackdata.com
    token: SECRETMETRICSTOKEN
gatus:
  token: |
    SECRETGATUSTOKEN
"#;

    fn write_tmp(content: &str) -> tempfile_guard::Tmp {
        tempfile_guard::Tmp::new(content)
    }

    /// 极简临时文件，避免新增依赖。
    mod tempfile_guard {
        use super::*;
        use std::path::PathBuf;

        pub struct Tmp(pub PathBuf);

        impl Tmp {
            pub fn new(content: &str) -> Self {
                let path = std::env::temp_dir().join(format!(
                    "pawpulse-hb-{}-{:?}.yaml",
                    std::process::id(),
                    std::thread::current().id()
                ));
                let mut f = std::fs::File::create(&path).unwrap();
                f.write_all(content.as_bytes()).unwrap();
                Tmp(path)
            }
        }

        impl Drop for Tmp {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
    }

    #[test]
    fn 正常解析() {
        let f = write_tmp(FULL);
        let hb = load_heartbeats(&f.0).unwrap();
        let mx = ServiceRef::new("mx-space", "mx-server");
        assert_eq!(
            hb.url(&mx, SinkKind::Betterstack).unwrap().expose(),
            "https://incidents.betterstack.com/api/v1/heartbeat/SECRETTOKENAAA"
        );
        assert!(hb.url(&mx, SinkKind::Pulsetic).is_some());
        let yb = ServiceRef::new("yugabyte", "yb-tserver");
        assert!(hb.url(&yb, SinkKind::Betterstack).is_some());
        assert!(hb.url(&yb, SinkKind::Pulsetic).is_none());
        assert!(
            hb.url(&ServiceRef::new("x", "y"), SinkKind::Betterstack)
                .is_none()
        );
        let m = hb.metrics().unwrap();
        assert_eq!(m.host, "s123.eu-nbg-2.betterstackdata.com");
        assert_eq!(m.token.expose(), "SECRETMETRICSTOKEN");
    }

    #[test]
    fn gatus_段解析并去掉首尾空白() {
        let f = write_tmp(FULL);
        let hb = load_heartbeats(&f.0).unwrap();
        // 块标量带尾部换行，进了 Authorization 头就是非法值。
        assert_eq!(hb.gatus().unwrap().token.expose(), "SECRETGATUSTOKEN");
        let mx = ServiceRef::new("mx-space", "mx-server");
        assert!(
            hb.url(&mx, SinkKind::Gatus)
                .unwrap()
                .expose()
                .ends_with("/external")
        );
        let f = write_tmp("heartbeats: {}\n");
        assert!(load_heartbeats(&f.0).unwrap().gatus().is_none());
    }

    #[test]
    fn 拒绝空的_gatus_token_和多余字段() {
        let f = write_tmp("heartbeats: {}\ngatus:\n  token: \"  \"\n");
        assert!(load_heartbeats(&f.0).is_err());
        let f = write_tmp("heartbeats: {}\ngatus:\n  token: t\n  url: https://x.invalid\n");
        assert!(load_heartbeats(&f.0).is_err());
    }

    #[test]
    fn 缺_metrics_段不报错() {
        let f = write_tmp("heartbeats:\n  a/b:\n    betterstack: https://example.invalid/hb/TOK\n");
        let hb = load_heartbeats(&f.0).unwrap();
        assert!(hb.metrics().is_none());
        assert!(
            hb.url(&ServiceRef::new("a", "b"), SinkKind::Betterstack)
                .is_some()
        );
    }

    #[test]
    fn debug_输出不含任何密钥() {
        let f = write_tmp(FULL);
        let hb = load_heartbeats(&f.0).unwrap();
        let dbg = format!("{hb:?}");
        for secret in [
            "SECRETTOKENAAA",
            "SECRETTOKENBBB",
            "SECRETTOKENCCC",
            "SECRETMETRICSTOKEN",
            "SECRETGATUSTOKEN",
            "probe.example.invalid",
            "incidents.betterstack.com",
            "app.pulsetic.com",
        ] {
            assert!(!dbg.contains(secret), "Debug 输出泄露了 {secret}");
        }
    }

    #[test]
    fn 文件不存在返回_io_错误() {
        let p = std::env::temp_dir().join("pawpulse-definitely-missing.yaml");
        let e = load_heartbeats(&p).unwrap_err();
        assert!(matches!(e, pawpulse::model::ConfigError::Io { .. }));
    }

    #[test]
    fn 格式错误的报错不回显内容() {
        // heartbeats 的值应是映射，这里误写成字符串：serde 默认会回显该字符串。
        let f = write_tmp("heartbeats:\n  a/b: https://example.invalid/hb/LEAKME\n");
        let e = load_heartbeats(&f.0).unwrap_err().to_string();
        assert!(!e.contains("LEAKME"), "错误信息泄露密钥: {e}");
        assert!(!e.contains("example.invalid"), "错误信息泄露 URL: {e}");
    }

    #[test]
    fn 拒绝空_url_和非法_service_键() {
        let f = write_tmp("heartbeats:\n  a/b:\n    betterstack: \"\"\n");
        assert!(load_heartbeats(&f.0).is_err());
        let f = write_tmp("heartbeats:\n  nosplit:\n    betterstack: https://x.invalid/1\n");
        assert!(load_heartbeats(&f.0).is_err());
    }
}
