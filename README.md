# news

A Rust CLI to read news, feeds, and releases

![news in a terminal](preview.png)

## Why this exists

Feeds give headlines; readers give pages full of scripts and layout. This tool
takes one source, follows each story to its article, and prints the text in the
terminal with nothing else around it.

## How it works

The selected source and topic choose an RSS feed, GitHub's trending page when
the source is `github`, or the GitHub releases API when it is
`omarchy-releases`. One HTTP client fetches the feed with TLS verification,
timeouts, redirect limits, and response size caps. Feeds and release notes are
parsed locally, and source-specific metadata is added where it matters: Hacker
News points and comments, GitHub language and star count, release tags, and the
linked domain for aggregators. DHH's blog arrives as an Atom feed with the full
post in each entry.

By default it prints the full article text. Omarchy and DHH supply the full
article in their feeds; BBC, Hacker News, and Lobsters pages are fetched and
extracted when needed. If extraction fails, the short feed summary is used.
`--summary` forces the short version, and `--json` prints the same data as
structured output.

Hacker News is read through the Algolia API, with the `best` list from the
Firebase API, so points and comments come from Hacker News itself. `all` fetches
the built-in sources in parallel and interleaves them, taking the newest story
from each source in turn. Feeds declared in the config are used like built-in
sources. `--search` and `--since` filter the fetched stories before article
text is downloaded.

Output is plain text with a headline, source line, URL, and article text,
wrapped to the terminal width. Output goes to stdout by default. `--pager` uses
`$PAGER`, or less when it is unset, and `--slow` prints at 1200 characters per
minute. The two flags are mutually exclusive.

## Usage

```text
news [OPTIONS] [SOURCE] [TOPIC]

Arguments:
  [SOURCE]  News source [bbc, dhh, github, hackernews, lobsters, omarchy,
            omarchy-releases, all, or a configured feed]
  [TOPIC]   Topic or time range for the source

Options:
  -n, --limit <N>       Number of stories (default: 8)
      --summary         Show a short summary instead of the full article
      --search <TEXT>   Only stories whose title or summary contains TEXT
      --since <WHEN>    Only stories published since YYYY-MM-DD, 7d, or 48h
      --json            Print JSON instead of formatted text
      --pager           Page output through $PAGER, or less
      --slow            Print output at 1200 characters per minute
      --sources         List sources and exit
      --no-links        Do not print article URLs
      --timeout <SECS>  HTTP timeout in seconds (default: 15)
  -h, --help            Print help
  -V, --version         Print version
```

```bash
news bbc
news bbc sport
news dhh
news github monthly
news hackernews ask
news all -n 5 --summary
news --search rust hackernews
news --since 2d bbc
news --summary bbc
news --slow bbc
news --json bbc -n 5
news omarchy-releases
news sources
```

## Notes

The default topic is each source's front page or daily range. BBC, GitHub,
Hacker News, and Lobsters accept their usual topic or time-range names;
`dhh`, `omarchy`, and `omarchy-releases` have no topics. `all` uses each
source's default topic.

Custom feeds are declared in the config with a name and a URL, then used like
any built-in source. They have no topics. `--search` and `--since` filter the
stories fetched for the run, not the whole archive.

## Config

Optional. Reads `~/.config/news/config.toml` if present, or
`%APPDATA%\news\config.toml` on Windows. Flags override the file; defaults
apply otherwise.

```toml
limit = 8
timeout = 15

[[feeds]]
name = "lwn"
url = "https://lwn.net/headlines/rss"
```

## Installation

**Requirements:** Rust 1.88+, `git`, a C toolchain, and CMake for the TLS
dependency.

```bash
cargo install --git https://github.com/batusaribay/news.git --locked
```

## License

This project is licensed under the [MIT License](LICENSE).
