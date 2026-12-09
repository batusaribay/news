mod config;
mod fetch;
mod render;
mod source;
mod story;

use std::collections::VecDeque;
use std::env;
use std::ffi::OsString;
use std::io::{self, BufWriter, ErrorKind, IsTerminal, Write};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
use clap::{CommandFactory, Parser};
use console::{Key, Term};

use crate::config::Config;
use crate::fetch::Filters;
use crate::render::{Renderer, terminal_width};
use crate::source::Source;
use crate::story::Story;
use theme::Theme;

const DEFAULT_CPM: u32 = 1200;
const SPEECH_WIDTH: usize = 1_000_000;

/// A Rust CLI to read news articles
#[derive(Debug, Parser)]
#[command(
    name = "news",
    version,
    about = "A Rust CLI to read news articles",
    styles = clap::builder::Styles::plain(),
    color = clap::ColorChoice::Never
)]
struct Cli {
    /// News source, all, or a configured feed (see --sources)
    #[arg(value_name = "SOURCE", required_unless_present = "sources")]
    source: Option<String>,

    /// Topic or time range for the source (e.g. sport, ask, monthly)
    #[arg(value_name = "TOPIC")]
    topic: Option<String>,

    /// Number of stories (default: 8)
    #[arg(short = 'n', long, value_name = "N", value_parser = parse_limit)]
    limit: Option<usize>,

    /// Show a short summary instead of the full article
    #[arg(long)]
    summary: bool,

    /// Only stories whose title or summary contains TEXT
    #[arg(long, value_name = "TEXT")]
    search: Option<String>,

    /// Only stories published since YYYY-MM-DD, 7d, or 48h
    #[arg(long, value_name = "WHEN")]
    since: Option<String>,

    /// Print all stories to stdout instead of opening the pager
    #[arg(long)]
    no_pager: bool,

    /// Print all stories instead of reading them one at a time
    #[arg(long, conflicts_with_all = ["slow", "json"])]
    print: bool,

    /// Print output at 1200 characters per minute
    #[arg(long, conflicts_with_all = ["json"])]
    slow: bool,

    /// Read the stories aloud with Piper
    #[arg(long, conflicts_with_all = ["json", "slow"])]
    speak: bool,

    /// List sources and exit
    #[arg(long)]
    sources: bool,

    /// Do not print article URLs
    #[arg(long)]
    no_links: bool,

    /// Do not wrap prose to the terminal width
    #[arg(long)]
    no_wrap: bool,

    /// Print JSON instead of formatted text
    #[arg(long)]
    json: bool,

    /// HTTP timeout in seconds (default: 15)
    #[arg(long, value_name = "SECS", value_parser = parse_timeout)]
    timeout: Option<u64>,
}

#[derive(Debug, Clone)]
enum Target {
    All,
    BuiltIn(Source),
    Custom { name: String, url: String },
}

impl Target {
    fn label(&self) -> &str {
        match self {
            Target::All => "all",
            Target::BuiltIn(source) => source.name(),
            Target::Custom { name, .. } => name,
        }
    }
}

fn parse_limit(value: &str) -> std::result::Result<usize, String> {
    let limit = value
        .parse::<usize>()
        .map_err(|_| "must be a whole number".to_string())?;
    if (1..=100).contains(&limit) {
        Ok(limit)
    } else {
        Err("must be between 1 and 100".to_string())
    }
}

fn parse_timeout(value: &str) -> std::result::Result<u64, String> {
    let timeout = value
        .parse::<u64>()
        .map_err(|_| "must be a whole number".to_string())?;
    if (1..=120).contains(&timeout) {
        Ok(timeout)
    } else {
        Err("must be between 1 and 120 seconds".to_string())
    }
}

fn parse_since(value: &str) -> std::result::Result<DateTime<Utc>, String> {
    let value = value.trim();
    let invalid = || format!("invalid --since '{value}'; use YYYY-MM-DD, 7d, or 48h");

    if let Some(number) = value.strip_suffix('d') {
        let days: i64 = number.parse().map_err(|_| invalid())?;
        if days < 0 {
            return Err(invalid());
        }
        let delta = ChronoDuration::try_days(days).ok_or_else(invalid)?;
        return Utc::now().checked_sub_signed(delta).ok_or_else(invalid);
    }
    if let Some(number) = value.strip_suffix('h') {
        let hours: i64 = number.parse().map_err(|_| invalid())?;
        if hours < 0 {
            return Err(invalid());
        }
        let delta = ChronoDuration::try_hours(hours).ok_or_else(invalid)?;
        return Utc::now().checked_sub_signed(delta).ok_or_else(invalid);
    }

    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| invalid())?;
    let naive = date.and_hms_opt(0, 0, 0).ok_or_else(invalid)?;
    Ok(DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc))
}

fn rewrite_sources(mut args: Vec<OsString>) -> Vec<OsString> {
    let mut skip_value = false;
    for arg in &mut args {
        if skip_value {
            skip_value = false;
            continue;
        }
        let Some(text) = arg.to_str() else {
            break;
        };
        if text == "--" {
            break;
        }
        if matches!(
            text,
            "-n" | "--limit" | "--timeout" | "--search" | "--since"
        ) {
            skip_value = true;
            continue;
        }
        if text.starts_with('-') && text.len() > 1 {
            continue;
        }
        if text == "sources" {
            *arg = OsString::from("--sources");
        }
        break;
    }
    args
}

fn resolve_target(name: &str, config: &Config) -> std::result::Result<Target, String> {
    if name.eq_ignore_ascii_case("all") {
        return Ok(Target::All);
    }
    if let Some(source) = Source::parse(name) {
        return Ok(Target::BuiltIn(source));
    }
    if let Some(feed) = config.custom_feed(name) {
        return Ok(Target::Custom {
            name: feed.name.clone(),
            url: feed.url.clone(),
        });
    }

    let mut names: Vec<String> = Source::ALL
        .iter()
        .map(|source| source.name().to_string())
        .collect();
    names.push("all".to_string());
    names.extend(config.feeds.iter().map(|feed| feed.name.clone()));
    Err(format!(
        "unknown source '{name}'; available: {}",
        names.join(", ")
    ))
}

/// On a terminal, read stories one at a time. Every other output mode wins.
fn interactive(cli: &Cli, stdin_tty: bool, stdout_tty: bool) -> bool {
    stdin_tty && stdout_tty && !cli.json && !cli.speak && !cli.slow && !cli.no_pager && !cli.print
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();

    if args.is_empty() {
        return print_help();
    }
    let args = rewrite_sources(args);

    let cli = Cli::parse_from(std::iter::once(OsString::from("news")).chain(args));

    let config = match config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("error: {error:#}");
            return ExitCode::from(1);
        }
    };

    if cli.sources {
        return print_sources(cli.json, &config);
    }

    let source_name = cli
        .source
        .as_deref()
        .expect("clap requires a source when --sources is absent");
    let target = match resolve_target(source_name, &config) {
        Ok(target) => target,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };

    let topic = cli
        .topic
        .as_deref()
        .map(str::trim)
        .filter(|topic| !topic.is_empty());
    match &target {
        Target::BuiltIn(source) => {
            if let Err(error) = source.validate_topic(topic) {
                eprintln!("error: {error:#}");
                return ExitCode::from(2);
            }
        }
        _ => {
            if topic.is_some() {
                eprintln!("error: {} has no topics", target.label());
                return ExitCode::from(2);
            }
        }
    }

    let since = match cli.since.as_deref().map(parse_since).transpose() {
        Ok(since) => since,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let filters = Filters {
        search: cli
            .search
            .as_deref()
            .map(str::trim)
            .filter(|search| !search.is_empty())
            .map(str::to_string),
        since,
    };

    let interactive = interactive(&cli, io::stdin().is_terminal(), io::stdout().is_terminal());
    let mode = output::Mode::resolve(cli.no_pager, cli.slow);

    match run(cli, mode, config, target, filters, interactive) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn print_help() -> ExitCode {
    let mut command = Cli::command();
    let result = command.print_help().and_then(|_| writeln!(io::stdout()));
    finish_output(result)
}

fn print_sources(json: bool, config: &Config) -> ExitCode {
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let result = (|| -> io::Result<()> {
        if json {
            let mut entries: Vec<serde_json::Value> = Source::ALL
                .iter()
                .map(|source| {
                    serde_json::json!({
                        "name": source.name(),
                        "description": source.description(),
                    })
                })
                .collect();
            for feed in &config.feeds {
                entries.push(serde_json::json!({
                    "name": feed.name,
                    "description": format!("Custom feed from {}", feed.url),
                    "url": feed.url,
                }));
            }
            serde_json::to_writer_pretty(&mut out, &entries).map_err(io::Error::other)?;
            writeln!(out)?;
        } else {
            let width = source_name_width(config);
            for source in Source::ALL {
                writeln!(out, "{:<width$} {}", source.name(), source.description())?;
            }
            for feed in &config.feeds {
                writeln!(out, "{:<width$} Custom feed from {}", feed.name, feed.url)?;
            }
        }
        out.flush()
    })();

    finish_output(result)
}

/// Pad names to the longest one, so a long feed does not push its description
/// out of the column the built-in sources use.
fn source_name_width(config: &Config) -> usize {
    Source::ALL
        .iter()
        .map(|source| source.name().len())
        .chain(config.feeds.iter().map(|feed| feed.name.len()))
        .max()
        .unwrap_or(0)
}

fn finish_output(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn fetch_all(
    client: &reqwest::blocking::Client,
    limit: usize,
    summary_only: bool,
    filters: &Filters,
    enrich: bool,
) -> Result<Vec<Story>> {
    let mut lists: Vec<VecDeque<Story>> = Vec::new();
    let mut failures = Vec::new();
    let mut succeeded = 0;

    thread::scope(|scope| {
        let handles: Vec<_> = Source::ALL
            .iter()
            .map(|&source| {
                scope.spawn(move || {
                    (
                        source,
                        fetch::fetch(source, None, client, limit, true, filters, false),
                    )
                })
            })
            .collect();

        for handle in handles {
            match handle.join() {
                Ok((_, Ok(found))) => {
                    succeeded += 1;
                    if !found.is_empty() {
                        lists.push(found.into());
                    }
                }
                Ok((source, Err(error))) => {
                    failures.push(format!("{}: {error:#}", source.name()));
                }
                Err(_) => failures.push("a source panicked".to_string()),
            }
        }
    });

    if succeeded == 0 {
        bail!("no source returned stories: {}", failures.join("; "));
    }
    for failure in failures {
        eprintln!("warning: {failure}");
    }

    let mut stories = Vec::new();
    while stories.len() < limit {
        let mut added = false;
        for list in &mut lists {
            if let Some(story) = list.pop_front() {
                stories.push(story);
                added = true;
                if stories.len() == limit {
                    break;
                }
            }
        }
        if !added {
            break;
        }
    }

    if enrich && !stories.is_empty() {
        fetch::enrich(&mut stories, client, summary_only);
    }
    Ok(stories)
}

fn run(
    cli: Cli,
    mode: output::Mode,
    config: Config,
    target: Target,
    filters: Filters,
    interactive: bool,
) -> Result<()> {
    let limit = cli.limit.or(config.limit).unwrap_or(config::DEFAULT_LIMIT);
    let timeout = cli
        .timeout
        .or(config.timeout)
        .unwrap_or(config::DEFAULT_TIMEOUT);
    let client = fetch::client(Duration::from_secs(timeout))?;

    let topic = cli
        .topic
        .as_deref()
        .map(str::trim)
        .filter(|topic| !topic.is_empty());
    let enrich = !interactive;
    let stories = match &target {
        Target::All => fetch_all(&client, limit, cli.summary, &filters, enrich)?,
        Target::BuiltIn(source) => fetch::fetch(
            *source,
            topic,
            &client,
            limit,
            cli.summary,
            &filters,
            enrich,
        )?,
        Target::Custom { name, url } => {
            fetch::fetch_custom(name, url, &client, limit, cli.summary, &filters, enrich)?
        }
    };

    let now = Utc::now();
    let width = if !cli.no_wrap && config.wrap.unwrap_or(true) {
        terminal_width()
    } else {
        0
    };

    if interactive {
        return read_stories(stories, &client, &cli, topic, now, width, mode);
    }

    if cli.json {
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        let stories: Vec<_> = stories
            .iter()
            .map(|story| {
                serde_json::json!({
                    "source": story.source,
                    "title": story.title,
                    "url": story.url,
                    "published": story.published.map(|date| date.to_rfc3339()),
                    "summary": story.summary,
                    "details": story.details,
                    "domain": story.domain,
                    "full": story.full,
                })
            })
            .collect();
        let value = serde_json::json!({
            "source": target.label(),
            "topic": topic,
            "stories": stories,
        });
        let printed = serde_json::to_writer_pretty(&mut out, &value)
            .map_err(io::Error::other)
            .and_then(|()| writeln!(out))
            .and_then(|()| out.flush());
        return match printed {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
            Err(error) => Err(error).context("could not write output"),
        };
    }

    let theme = if mode.decorated() {
        Theme::auto()
    } else {
        Theme::plain()
    };

    let printed = match mode {
        output::Mode::Pager => {
            let mut buffer = Vec::new();
            let mut renderer = Renderer::new(&mut buffer, width, !cli.no_links, theme, None);
            for story in &stories {
                renderer.print_story(topic, story, now, cli.summary)?;
            }
            renderer.flush()?;
            let text = String::from_utf8_lossy(&buffer);
            output::write(&text, mode)
        }
        output::Mode::Stdout | output::Mode::Slow => {
            let cpm = (mode == output::Mode::Slow).then_some(DEFAULT_CPM);
            let stdout = io::stdout();
            let mut out = BufWriter::new(stdout.lock());
            let mut renderer = Renderer::new(&mut out, width, !cli.no_links, theme, cpm);
            for story in &stories {
                renderer.print_story(topic, story, now, cli.summary)?;
            }
            renderer.flush()
        }
    };

    match printed {
        Ok(()) => {
            if cli.speak {
                speak_stories(&stories, topic, now, &cli)?;
            }
            Ok(())
        }
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error).context("could not write output"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Next,
    Previous,
    Quit,
}

fn choice_for(key: &Key) -> Option<Choice> {
    match key {
        Key::Char('n' | 'N') | Key::Enter | Key::Char(' ') => Some(Choice::Next),
        Key::Char('p' | 'P') => Some(Choice::Previous),
        Key::Char('q' | 'Q') | Key::Escape | Key::CtrlC => Some(Choice::Quit),
        _ => None,
    }
}

fn read_choice(term: &Term, index: usize, total: usize) -> io::Result<Choice> {
    loop {
        let mut hint = format!("Story {} of {}", index + 1, total);
        if index + 1 < total {
            hint.push_str(" · n next");
        }
        if index > 0 {
            hint.push_str(" · p previous");
        }
        hint.push_str(" · q quit");
        term.write_line(&hint)?;

        let key = term.read_key()?;
        term.clear_last_lines(1)?;
        if let Some(choice) = choice_for(&key) {
            return Ok(choice);
        }
    }
}

fn read_stories(
    mut stories: Vec<Story>,
    client: &reqwest::blocking::Client,
    cli: &Cli,
    topic: Option<&str>,
    now: DateTime<Utc>,
    width: usize,
    mode: output::Mode,
) -> Result<()> {
    if stories.is_empty() {
        return Ok(());
    }
    let total = stories.len();
    let theme = Theme::auto();
    let term = Term::stdout();
    let mut index = 0;

    loop {
        fetch::enrich(
            std::slice::from_mut(&mut stories[index]),
            client,
            cli.summary,
        );

        let mut buffer = Vec::new();
        {
            let mut renderer = Renderer::new(&mut buffer, width, !cli.no_links, theme, None);
            renderer.print_story(topic, &stories[index], now, cli.summary)?;
            renderer.flush()?;
        }

        let mut text = String::from_utf8_lossy(&buffer).into_owned();
        if index + 1 < total {
            text.push('\n');
        }
        match output::write(&text, mode) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::BrokenPipe => {}
            Err(error) => {
                return Err(error).with_context(|| format!("could not page story {}", index + 1));
            }
        }

        if total == 1 {
            return Ok(());
        }

        match read_choice(&term, index, total)? {
            Choice::Quit => return Ok(()),
            Choice::Next => {
                if index + 1 >= total {
                    return Ok(());
                }
                index += 1;
            }
            Choice::Previous => index = index.saturating_sub(1),
        }
    }
}

fn speak_stories(
    stories: &[Story],
    topic: Option<&str>,
    now: DateTime<Utc>,
    cli: &Cli,
) -> Result<()> {
    let mut buffer = Vec::new();
    let mut renderer = Renderer::new(&mut buffer, SPEECH_WIDTH, false, Theme::plain(), None);
    for story in stories {
        renderer.print_story(topic, story, now, cli.summary)?;
    }
    renderer.flush()?;
    speak::say(&String::from_utf8_lossy(&buffer)).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FeedConfig;
    use chrono::TimeZone;

    #[test]
    fn parses_one_source_and_topic() {
        let cli = Cli::try_parse_from(["news", "hackernews", "ask"]).unwrap();
        assert_eq!(cli.source.as_deref(), Some("hackernews"));
        assert_eq!(cli.topic.as_deref(), Some("ask"));
        assert!(!cli.no_links);
        assert!(!cli.sources);
        assert!(!cli.summary);
    }

    #[test]
    fn no_pager_and_slow_are_compatible() {
        assert!(Cli::try_parse_from(["news", "--no-pager", "--slow", "bbc"]).is_ok());
        assert!(Cli::try_parse_from(["news", "bbc"]).is_ok());
    }

    #[test]
    fn print_mode_conflicts_with_other_output_modes() {
        assert!(Cli::try_parse_from(["news", "--print", "bbc"]).is_ok());
        assert!(Cli::try_parse_from(["news", "--print", "--no-pager", "bbc"]).is_ok());
        assert!(Cli::try_parse_from(["news", "--print", "--speak", "bbc"]).is_ok());
        for args in [
            ["news", "--print", "--slow", "bbc"],
            ["news", "--print", "--json", "bbc"],
        ] {
            assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn reads_on_a_terminal_unless_another_mode_is_chosen() {
        let cli = Cli::try_parse_from(["news", "hackernews"]).unwrap();
        assert!(interactive(&cli, true, true));
        assert!(!interactive(&cli, false, true));
        assert!(!interactive(&cli, true, false));

        for args in [
            ["news", "--print", "hackernews"],
            ["news", "--no-pager", "hackernews"],
            ["news", "--slow", "hackernews"],
            ["news", "--json", "hackernews"],
            ["news", "--speak", "hackernews"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(!interactive(&cli, true, true), "{args:?}");
        }
    }

    #[test]
    fn maps_reading_keys() {
        assert_eq!(choice_for(&Key::Char('n')), Some(Choice::Next));
        assert_eq!(choice_for(&Key::Char('N')), Some(Choice::Next));
        assert_eq!(choice_for(&Key::Enter), Some(Choice::Next));
        assert_eq!(choice_for(&Key::Char(' ')), Some(Choice::Next));
        assert_eq!(choice_for(&Key::Char('p')), Some(Choice::Previous));
        assert_eq!(choice_for(&Key::Char('P')), Some(Choice::Previous));
        assert_eq!(choice_for(&Key::Char('q')), Some(Choice::Quit));
        assert_eq!(choice_for(&Key::Char('Q')), Some(Choice::Quit));
        assert_eq!(choice_for(&Key::Escape), Some(Choice::Quit));
        assert_eq!(choice_for(&Key::CtrlC), Some(Choice::Quit));
        assert_eq!(choice_for(&Key::Char('x')), None);
    }

    #[test]
    fn rewrites_the_sources_shorthand_after_flags() {
        let args = vec![OsString::from("--json"), OsString::from("sources")];
        assert_eq!(
            rewrite_sources(args),
            vec![OsString::from("--json"), OsString::from("--sources")]
        );

        let args = vec![
            OsString::from("-n"),
            OsString::from("5"),
            OsString::from("sources"),
        ];
        assert_eq!(
            rewrite_sources(args),
            vec![
                OsString::from("-n"),
                OsString::from("5"),
                OsString::from("--sources")
            ]
        );

        let args = vec![
            OsString::from("--search"),
            OsString::from("sources"),
            OsString::from("sources"),
        ];
        assert_eq!(
            rewrite_sources(args),
            vec![
                OsString::from("--search"),
                OsString::from("sources"),
                OsString::from("--sources")
            ]
        );

        let args = vec![OsString::from("bbc"), OsString::from("sources")];
        assert_eq!(rewrite_sources(args.clone()), args);
    }

    #[test]
    fn source_is_required() {
        assert!(Cli::try_parse_from(["news"]).is_err());
    }

    #[test]
    fn source_listing_still_validates_all_options() {
        let cli = Cli::try_parse_from(["news", "--sources", "--json"]).unwrap();
        assert!(cli.sources);
        assert!(cli.json);
        assert!(Cli::try_parse_from(["news", "--sources", "--timeout", "0"]).is_err());
        assert!(Cli::try_parse_from(["news", "--sources", "--unknown"]).is_err());
    }

    #[test]
    fn help_has_no_terminal_styling() {
        let help = Cli::command().render_help().to_string();
        assert!(!help.contains('\x1b'));
    }

    #[test]
    fn resolves_builtin_all_and_custom_sources() {
        let config = Config {
            limit: None,
            timeout: None,
            wrap: None,
            feeds: vec![FeedConfig {
                name: "lwn".to_string(),
                url: "https://lwn.net/headlines/rss".to_string(),
            }],
        };

        assert!(matches!(resolve_target("all", &config), Ok(Target::All)));
        assert!(matches!(
            resolve_target("HN", &config),
            Ok(Target::BuiltIn(Source::Hn))
        ));
        match resolve_target("LWN", &config) {
            Ok(Target::Custom { name, url }) => {
                assert_eq!(name, "lwn");
                assert_eq!(url, "https://lwn.net/headlines/rss");
            }
            other => panic!("unexpected target: {other:?}"),
        }
        assert!(resolve_target("nope", &config).is_err());
    }

    #[test]
    fn source_listing_pads_to_the_longest_name() {
        assert_eq!(
            source_name_width(&Config::default()),
            "omarchy-releases".len()
        );

        let config = Config {
            feeds: vec![FeedConfig {
                name: "a-much-longer-feed".to_string(),
                url: "https://example.com/rss".to_string(),
            }],
            ..Config::default()
        };
        assert_eq!(source_name_width(&config), "a-much-longer-feed".len());
    }

    #[test]
    fn parses_since_dates_and_windows() {
        assert_eq!(
            parse_since("2026-12-03").unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 3, 0, 0, 0).unwrap()
        );
        assert!(parse_since("7d").unwrap() < Utc::now());
        assert!(parse_since("48h").unwrap() < Utc::now());
        for value in ["nope", "2026-13-01", "-1d", "1w"] {
            assert!(parse_since(value).is_err(), "{value}");
        }
    }

    #[test]
    fn rejects_windows_that_overflow_the_calendar() {
        for value in ["100000000d", "200000000000d", "100000000000h"] {
            assert!(parse_since(value).is_err(), "{value}");
        }
    }
}
