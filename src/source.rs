use anyhow::{Result, bail};
use clap::ValueEnum;

/// A news source supported by the reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Source {
    #[value(name = "bbc")]
    Bbc,
    #[value(name = "dhh")]
    Dhh,
    #[value(name = "github")]
    Github,
    #[value(name = "hackernews")]
    Hn,
    #[value(name = "lobsters")]
    Lobsters,
    #[value(name = "omarchy")]
    Omarchy,
    #[value(name = "omarchy-releases")]
    OmarchyReleases,
}

impl Source {
    /// Sources in the order shown by the `sources` command and help.
    pub const ALL: [Source; 7] = [
        Source::Bbc,
        Source::Dhh,
        Source::Github,
        Source::Hn,
        Source::Lobsters,
        Source::Omarchy,
        Source::OmarchyReleases,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Source::Bbc => "bbc",
            Source::Dhh => "dhh",
            Source::Github => "github",
            Source::Hn => "hackernews",
            Source::Lobsters => "lobsters",
            Source::Omarchy => "omarchy",
            Source::OmarchyReleases => "omarchy-releases",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::Bbc => "BBC News",
            Source::Dhh => "DHH",
            Source::Github => "GitHub Trending",
            Source::Hn => "Hacker News",
            Source::Lobsters => "Lobsters",
            Source::Omarchy => "Omarchy News",
            Source::OmarchyReleases => "Omarchy Releases",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "bbc" => Some(Self::Bbc),
            "dhh" => Some(Self::Dhh),
            "github" => Some(Self::Github),
            "hackernews" | "hacker-news" | "hn" => Some(Self::Hn),
            "lobsters" => Some(Self::Lobsters),
            "omarchy" => Some(Self::Omarchy),
            "omarchy-releases" | "omarchy_releases" => Some(Self::OmarchyReleases),
            _ => None,
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Source::Bbc => "General world and UK news.",
            Source::Dhh => "David Heinemeier Hansson's writing on HEY World.",
            Source::Github => "Repositories gaining stars on GitHub.",
            Source::Hn => "Technology and startup discussion.",
            Source::Lobsters => "Computing and technology links from the community.",
            Source::Omarchy => "Release notes and news from Omarchy.",
            Source::OmarchyReleases => "Latest releases from the Omarchy repository.",
        }
    }

    /// RSS/Atom feed for the source and topic.
    pub fn feed_url(self, topic: Option<&str>) -> Result<String> {
        match self {
            Source::Bbc => bbc_feed(topic),
            Source::Dhh => {
                if topic.is_some() {
                    bail!("DHH has no topics");
                }
                Ok("https://world.hey.com/dhh/feed.atom".to_string())
            }
            Source::Lobsters => lobsters_feed(topic),
            Source::Hn => bail!("Hacker News is not an RSS source"),
            Source::Omarchy => {
                if topic.is_some() {
                    bail!("Omarchy News has no topics");
                }
                Ok("https://omarchy.org/news/rss.xml".to_string())
            }
            Source::Github => bail!("GitHub Trending is not an RSS source"),
            Source::OmarchyReleases => bail!("Omarchy Releases uses the GitHub API"),
        }
    }

    /// Check a topic without constructing a request or touching the network.
    pub fn validate_topic(self, topic: Option<&str>) -> Result<()> {
        match self {
            Source::Github => github_trending_url(topic).map(|_| ()),
            Source::Hn => hn_topic(topic).map(|_| ()),
            Source::OmarchyReleases => {
                if topic.is_some() {
                    bail!("Omarchy Releases has no topics");
                }
                Ok(())
            }
            _ => self.feed_url(topic).map(|_| ()),
        }
    }
}

/// GitHub's trending page range.
pub fn github_trending_url(topic: Option<&str>) -> Result<String> {
    let topic = normalize(topic);
    let since = match topic.as_deref() {
        None | Some("daily") | Some("day") | Some("today") => "daily",
        Some("weekly") | Some("week") => "weekly",
        Some("monthly") | Some("month") => "monthly",
        Some(other) => {
            bail!("unknown GitHub range '{other}'; use: daily, weekly, monthly")
        }
    };

    Ok(format!("https://github.com/trending?since={since}"))
}

fn bbc_feed(topic: Option<&str>) -> Result<String> {
    let topic = normalize(topic);
    let url = match topic.as_deref() {
        None | Some("top") | Some("news") | Some("headlines") => {
            "https://feeds.bbci.co.uk/news/rss.xml"
        }
        Some("world") => "https://feeds.bbci.co.uk/news/world/rss.xml",
        Some("uk") => "https://feeds.bbci.co.uk/news/uk/rss.xml",
        Some("business") => "https://feeds.bbci.co.uk/news/business/rss.xml",
        Some("politics") => "https://feeds.bbci.co.uk/news/politics/rss.xml",
        Some("health") => "https://feeds.bbci.co.uk/news/health/rss.xml",
        Some("education") => "https://feeds.bbci.co.uk/news/education/rss.xml",
        Some("science") | Some("environment") | Some("science-and-environment") => {
            "https://feeds.bbci.co.uk/news/science_and_environment/rss.xml"
        }
        Some("technology") | Some("tech") => "https://feeds.bbci.co.uk/news/technology/rss.xml",
        Some("entertainment") | Some("arts") => {
            "https://feeds.bbci.co.uk/news/entertainment_and_arts/rss.xml"
        }
        Some("sport") | Some("sports") => "https://feeds.bbci.co.uk/sport/rss.xml",
        Some("football") => "https://feeds.bbci.co.uk/sport/football/rss.xml",
        Some(other) => bail!(
            "unknown BBC topic '{other}'; use: top, world, uk, business, politics, health, education, science, technology, entertainment, sport, football"
        ),
    };

    Ok(url.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HnTopic {
    FrontPage,
    Newest,
    Ask,
    Show,
    Jobs,
    Best,
}

pub fn hn_topic(topic: Option<&str>) -> Result<HnTopic> {
    let topic = normalize(topic);
    match topic.as_deref() {
        None | Some("frontpage") | Some("top") | Some("front") => Ok(HnTopic::FrontPage),
        Some("newest") | Some("new") => Ok(HnTopic::Newest),
        Some("ask") => Ok(HnTopic::Ask),
        Some("show") => Ok(HnTopic::Show),
        Some("jobs") => Ok(HnTopic::Jobs),
        Some("best") => Ok(HnTopic::Best),
        Some(other) => bail!(
            "unknown Hacker News topic '{other}'; use: frontpage, newest, ask, show, jobs, best"
        ),
    }
}

fn lobsters_feed(topic: Option<&str>) -> Result<String> {
    let Some(tag) = normalize(topic) else {
        return Ok("https://lobste.rs/rss".to_string());
    };

    if !tag
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        bail!("invalid Lobsters tag '{tag}'; use letters, numbers, '-' or '_'");
    }

    Ok(format!("https://lobste.rs/t/{tag}.rss"))
}

fn normalize(topic: Option<&str>) -> Option<String> {
    topic
        .map(str::trim)
        .filter(|topic| !topic.is_empty())
        .map(str::to_ascii_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hackernews_uses_its_full_name() {
        assert_eq!(
            Source::Hn.to_possible_value().unwrap().get_name(),
            "hackernews"
        );
    }

    #[test]
    fn every_source_has_a_description() {
        for source in Source::ALL {
            assert!(!source.description().is_empty());
            assert!(!source.name().is_empty());
        }
    }

    #[test]
    fn builds_default_feeds() {
        assert_eq!(
            Source::Bbc.feed_url(None).unwrap(),
            "https://feeds.bbci.co.uk/news/rss.xml"
        );
        assert_eq!(
            Source::Lobsters.feed_url(None).unwrap(),
            "https://lobste.rs/rss"
        );
        assert_eq!(
            Source::Dhh.feed_url(None).unwrap(),
            "https://world.hey.com/dhh/feed.atom"
        );
        assert!(Source::Hn.feed_url(None).is_err());
        assert_eq!(hn_topic(None).unwrap(), HnTopic::FrontPage);
        assert_eq!(
            Source::Omarchy.feed_url(None).unwrap(),
            "https://omarchy.org/news/rss.xml"
        );
        assert!(Source::OmarchyReleases.feed_url(None).is_err());
    }

    #[test]
    fn builds_topic_feeds() {
        assert_eq!(
            Source::Bbc.feed_url(Some("Sport")).unwrap(),
            "https://feeds.bbci.co.uk/sport/rss.xml"
        );
        assert_eq!(hn_topic(Some("ask")).unwrap(), HnTopic::Ask);
        assert_eq!(hn_topic(Some("BEST")).unwrap(), HnTopic::Best);
        assert_eq!(
            Source::Lobsters.feed_url(Some("rust")).unwrap(),
            "https://lobste.rs/t/rust.rss"
        );
        assert_eq!(
            github_trending_url(Some("monthly")).unwrap(),
            "https://github.com/trending?since=monthly"
        );
    }

    #[test]
    fn rejects_unknown_topics() {
        assert!(Source::Bbc.feed_url(Some("gossip")).is_err());
        assert!(hn_topic(Some("gossip")).is_err());
        assert!(Source::Omarchy.feed_url(Some("sport")).is_err());
        assert!(Source::OmarchyReleases.feed_url(Some("sport")).is_err());
        assert!(Source::Dhh.feed_url(Some("sport")).is_err());
        assert!(Source::Lobsters.feed_url(Some("rust lang")).is_err());
        assert!(github_trending_url(Some("yearly")).is_err());
    }
}
