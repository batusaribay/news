mod config;
mod fetch;
mod output;
mod render;
mod source;
mod story;
mod theme;

use std::env;
use std::ffi::OsString;
use std::io::{self, BufWriter, ErrorKind, Write};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;
use clap::{CommandFactory, Parser};

use crate::render::{Renderer, terminal_width};
use crate::source::Source;
use crate::theme::Theme;

const DEFAULT_CPM: u32 = 1200;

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
    /// News source
    #[arg(value_enum, value_name = "SOURCE", required_unless_present = "sources")]
    source: Option<Source>,

    /// Topic or time range for the source (e.g. sport, ask, monthly)
    #[arg(value_name = "TOPIC")]
    topic: Option<String>,

    /// Number of stories (default: 8)
    #[arg(short = 'n', long, value_name = "N", value_parser = parse_limit)]
    limit: Option<usize>,

    /// Show a short summary instead of the full article
    #[arg(long)]
    summary: bool,

    /// Page long output through less
    #[arg(long, conflicts_with_all = ["editor", "slow", "json"])]
    pager: bool,

    /// Open output in $EDITOR
    #[arg(long, conflicts_with_all = ["pager", "slow", "json"])]
    editor: bool,

    /// Print output at 1200 characters per minute
    #[arg(long, conflicts_with_all = ["pager", "editor", "json"])]
    slow: bool,

    /// List sources and exit
    #[arg(long)]
    sources: bool,

    /// Do not print article URLs
    #[arg(long)]
    no_links: bool,

    /// Print JSON instead of formatted text
    #[arg(long)]
    json: bool,

    /// HTTP timeout in seconds (default: 15)
    #[arg(long, value_name = "SECS", value_parser = parse_timeout)]
    timeout: Option<u64>,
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
        if matches!(text, "-n" | "--limit" | "--timeout") {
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

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();

    if args.is_empty() {
        return print_help();
    }
    let args = rewrite_sources(args);

    let cli = Cli::parse_from(std::iter::once(OsString::from("news")).chain(args));
    if cli.sources {
        return print_sources(cli.json);
    }

    if let Some(source) = cli.source {
        let topic = cli
            .topic
            .as_deref()
            .map(str::trim)
            .filter(|topic| !topic.is_empty());
        if let Err(error) = source.validate_topic(topic) {
            eprintln!("error: {error:#}");
            return ExitCode::from(2);
        }
    }

    let mode = match output::Mode::resolve(cli.pager, cli.editor, cli.slow) {
        Ok(mode) => mode,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };

    match run(cli, mode) {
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

fn print_sources(json: bool) -> ExitCode {
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let result = (|| -> io::Result<()> {
        if json {
            let sources: Vec<_> = Source::ALL
                .iter()
                .map(|source| {
                    serde_json::json!({
                        "name": source.name(),
                        "description": source.description(),
                    })
                })
                .collect();
            serde_json::to_writer_pretty(&mut out, &sources).map_err(io::Error::other)?;
            writeln!(out)?;
        } else {
            for source in Source::ALL {
                writeln!(out, "{:<11} {}", source.name(), source.description())?;
            }
        }
        out.flush()
    })();

    finish_output(result)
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

fn run(cli: Cli, mode: output::Mode) -> Result<()> {
    let config = config::load()?;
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
    let source = cli
        .source
        .expect("clap requires a source when --sources is absent");
    let stories = fetch::fetch(source, topic, &client, limit, cli.summary)?;

    let now = Utc::now();
    let width = terminal_width();

    if cli.json {
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        let stories: Vec<_> = stories
            .iter()
            .map(|story| {
                serde_json::json!({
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
            "source": source.name(),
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
        Theme::from_env()
    } else {
        Theme::plain()
    };

    let printed = match mode {
        output::Mode::Pager | output::Mode::Editor => {
            let mut buffer = Vec::new();
            let mut renderer = Renderer::new(&mut buffer, width, !cli.no_links, theme, None);
            for story in &stories {
                renderer.print_story(source, topic, story, now, cli.summary)?;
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
                renderer.print_story(source, topic, story, now, cli.summary)?;
            }
            renderer.flush()
        }
    };

    match printed {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error).context("could not write output"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_source_and_topic() {
        let cli = Cli::try_parse_from(["news", "hackernews", "ask"]).unwrap();
        assert_eq!(cli.source, Some(Source::Hn));
        assert_eq!(cli.topic.as_deref(), Some("ask"));
        assert!(!cli.no_links);
        assert!(!cli.sources);
        assert!(!cli.summary);
    }

    #[test]
    fn output_modes_conflict() {
        assert!(Cli::try_parse_from(["news", "--pager", "--editor", "bbc"]).is_err());
        assert!(Cli::try_parse_from(["news", "--slow", "bbc"]).is_ok());
        assert!(Cli::try_parse_from(["news", "bbc"]).is_ok());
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
}
