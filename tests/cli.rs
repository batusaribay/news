use std::process::{Command, Output, Stdio};

fn news(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_news"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("failed to run news")
}

static NEXT_CONFIG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn news_with_config(args: &[&str], contents: &str) -> Output {
    let dir = std::env::temp_dir().join(format!(
        "news-config-test-{}-{}",
        std::process::id(),
        NEXT_CONFIG.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("news")).unwrap();
    std::fs::write(dir.join("news/config.toml"), contents).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_news"))
        .args(args)
        .env("XDG_CONFIG_HOME", &dir)
        .stdin(Stdio::null())
        .output()
        .expect("failed to run news");

    std::fs::remove_dir_all(&dir).unwrap();
    out
}

#[test]
fn no_arguments_prints_plain_help() {
    let out = news(&[]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Usage: news"));
    assert!(!text.contains('\u{1b}'));
}

#[test]
fn lists_sources_in_text_and_json() {
    let out = news(&["--sources"]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("bbc"));
    assert!(text.contains("hackernews"));
    assert!(!text.contains('\u{1b}'));

    let out = news(&["--sources", "--json"]);
    assert!(out.status.success());
    let sources: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("valid JSON");
    assert!(
        sources
            .as_array()
            .expect("source array")
            .iter()
            .any(|source| source["name"] == "bbc")
    );
}

#[test]
fn unknown_sources_are_usage_errors() {
    let out = news(&["nope"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown source"));
}

#[test]
fn topics_that_do_not_apply_fail_before_fetching() {
    for args in [
        vec!["dhh", "sport"],
        vec!["omarchy", "sport"],
        vec!["omarchy-releases", "sport"],
        vec!["all", "sport"],
    ] {
        let out = news(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn invalid_since_is_a_usage_error() {
    let out = news(&["--since", "nope", "bbc"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--since"));
}

#[test]
fn speak_rejects_other_output_modes() {
    for args in [
        ["--speak", "--json", "bbc"],
        ["--speak", "--pager", "bbc"],
        ["--speak", "--slow", "bbc"],
    ] {
        let out = news(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn pager_requires_a_terminal() {
    let out = news(&["--pager", "bbc"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("needs a terminal"));
}

#[test]
fn rejects_bad_limit_and_missing_search_value() {
    let out = news(&["-n", "0", "bbc"]);
    assert_eq!(out.status.code(), Some(2));

    let out = news(&["bbc", "--search"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn configured_feeds_are_listed_and_usable() {
    let config = "[[feeds]]\nname = \"lwn\"\nurl = \"https://lwn.net/headlines/rss\"\n";

    let out = news_with_config(&["--sources"], config);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("lwn"));

    let out = news_with_config(&["lwn", "sport"], config);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no topics"));
}

#[test]
fn invalid_config_is_a_runtime_error() {
    let out = news_with_config(
        &["--sources"],
        "[[feeds]]\nname = \"bbc\"\nurl = \"https://example.com/rss\"\n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("reserved"));
}
