//! `pawpulse upgrade` 的纯函数：平台包名、版本比较、校验和。

use pawpulse::cli::upgrade::{
    asset_name, expected_sha256, is_newer, is_valid_tag, same_version, sha256_hex,
    tag_from_location, version_from_output,
};

#[test]
fn asset_names_match_the_release_workflow() {
    assert_eq!(
        asset_name("linux", "x86_64"),
        Some("pawpulse-linux-amd64.tar.gz")
    );
    assert_eq!(
        asset_name("linux", "aarch64"),
        Some("pawpulse-linux-arm64.tar.gz")
    );
    assert_eq!(
        asset_name("macos", "aarch64"),
        Some("pawpulse-darwin-arm64.tar.gz")
    );
    assert_eq!(asset_name("macos", "x86_64"), None, "没有 Intel Mac 的包");
    assert_eq!(asset_name("windows", "x86_64"), None);
}

#[test]
fn latest_tag_comes_from_the_redirect() {
    let base = "https://github.com/binaryYuki/pawpulse/releases";
    assert_eq!(
        tag_from_location(&format!("{base}/tag/v0.3.1")).as_deref(),
        Some("v0.3.1")
    );
    assert_eq!(
        tag_from_location(&format!("{base}/tag/v1.0.0-rc1?x=1")).as_deref(),
        Some("v1.0.0-rc1")
    );
    // 没有发布过时 GitHub 重定向回 /releases
    assert_eq!(tag_from_location(base), None);
    assert_eq!(tag_from_location(&format!("{base}/tag/")), None);
    assert_eq!(tag_from_location(&format!("{base}/tag/..%2Fevil")), None);
}

#[test]
fn tags_are_restricted_to_version_characters() {
    assert!(is_valid_tag("v0.3.1"));
    assert!(is_valid_tag("v1.0.0-rc1+build.5"));
    for bad in ["", "v1/../x", "v1 2", "v1;rm", &"v".repeat(65)] {
        assert!(!is_valid_tag(bad), "{bad:?}");
    }
}

#[test]
fn version_comparison() {
    assert_eq!(is_newer("0.3.0", "v0.3.1"), Some(true));
    assert_eq!(
        is_newer("0.3.0", "v0.10.0"),
        Some(true),
        "按数字比，不按字符串比"
    );
    assert_eq!(is_newer("0.3.0", "v0.3.0"), Some(false));
    assert_eq!(is_newer("0.3.1", "v0.3.0"), Some(false), "不会自动降级");
    assert_eq!(
        is_newer("1.0.0-rc1", "v1.0.0"),
        Some(true),
        "正式版比同号预发布新"
    );
    assert_eq!(is_newer("1.0.0", "v1.0.0-rc2"), Some(false));
    assert_eq!(is_newer("0.3.0", "nightly"), None);
    assert_eq!(is_newer("0.3.0", "v0.3"), None);

    assert!(same_version("0.3.0", "v0.3.0"));
    assert!(!same_version("0.3.0", "v0.3.1"));
    assert_eq!(version_from_output("pawpulse 0.3.1\n"), Some("0.3.1"));
    assert_eq!(version_from_output("cloudflared 2026.1"), None);
}

#[test]
fn checksum_lookup_and_digest() {
    let a = "a".repeat(64);
    let b = "B".repeat(64);
    let sums = format!(
        "{a}  pawpulse-linux-amd64.tar.gz\n{b} *pawpulse-linux-arm64.tar.gz\nnot-a-sum  x\n"
    );
    assert_eq!(
        expected_sha256(&sums, "pawpulse-linux-amd64.tar.gz"),
        Some(a)
    );
    assert_eq!(
        expected_sha256(&sums, "pawpulse-linux-arm64.tar.gz"),
        Some("b".repeat(64)),
        "二进制模式的 * 前缀与大写都接受"
    );
    assert_eq!(expected_sha256(&sums, "pawpulse-darwin-arm64.tar.gz"), None);
    assert_eq!(
        expected_sha256(&sums, "x"),
        None,
        "不是 64 位十六进制的行不算"
    );

    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
