//! 语言的解析与命令行帮助翻译表的完整性。

use pawpulse::i18n::{Lang, resolve};

#[test]
fn parse_accepts_common_spellings() {
    for s in ["en", "EN", "english", "en_US.UTF-8", " en\n"] {
        assert_eq!(Lang::parse(s), Some(Lang::En), "{s:?}");
    }
    for s in ["cn", "CN", "zh", "zh-CN", "zh_CN.UTF-8", "chinese", "cn\n"] {
        assert_eq!(Lang::parse(s), Some(Lang::Cn), "{s:?}");
    }
    for s in ["", "fr", "c", "C.UTF-8", "POSIX"] {
        assert_eq!(Lang::parse(s), None, "{s:?}");
    }
    assert_eq!("cn".parse::<Lang>(), Ok(Lang::Cn));
    assert!("klingon".parse::<Lang>().is_err());
}

#[test]
fn resolution_order_is_env_then_system_then_user_then_english() {
    assert_eq!(resolve(None, None, None), Lang::En, "默认英文");
    assert_eq!(resolve(None, None, Some("cn\n")), Lang::Cn);
    assert_eq!(
        resolve(None, Some("en"), Some("cn")),
        Lang::En,
        "全机设置优先于用户设置"
    );
    assert_eq!(
        resolve(Some("cn"), Some("en"), Some("en")),
        Lang::Cn,
        "环境变量最优先"
    );
    // 认不出来的值当作没设，继续往下找。
    assert_eq!(resolve(Some("fr"), Some("cn"), None), Lang::Cn);
    assert_eq!(resolve(Some(""), Some("garbage"), None), Lang::En);
}
