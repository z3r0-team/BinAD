use reqwest::Client;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use url::Url;

use crate::models::{DetectedLink, DownloadJob, JobStatus, LinkPreview, Platform};

const TRACKING_PARAMS: &[&str] = &[
    "si",
    "feature",
    "pp",
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "fbclid",
    "gclid",
    "ref",
    "in",
];

pub fn clean_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let Ok(mut parsed) = Url::parse(trimmed) else {
        return trimmed.to_string();
    };

    let kept_pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| {
            let lower = k.to_ascii_lowercase();
            !TRACKING_PARAMS.contains(&lower.as_str())
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    if kept_pairs.is_empty() {
        parsed.set_query(None);
    } else {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in kept_pairs {
            ser.append_pair(&k, &v);
        }
        parsed.set_query(Some(&ser.finish()));
    }
    parsed.set_fragment(None);
    parsed.to_string()
}

pub fn detect_platform(raw_url: &str) -> Platform {
    let trimmed = raw_url.trim();
    let parsed = match Url::parse(trimmed) {
        Ok(u) => u,
        Err(_) => return Platform::Unknown,
    };

    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Platform::Unknown;
    }

    let host = match parsed.host_str() {
        Some(h) => h.to_ascii_lowercase(),
        None => return Platform::Unknown,
    };

    if host == "youtu.be"
        || host == "youtube.com"
        || host.ends_with(".youtube.com")
        || host == "youtube-nocookie.com"
        || host.ends_with(".youtube-nocookie.com")
    {
        return Platform::Youtube;
    }

    if host == "soundcloud.com"
        || host.ends_with(".soundcloud.com")
        || host == "snd.sc"
    {
        return Platform::Soundcloud;
    }

    if host == "bandcamp.com" || host.ends_with(".bandcamp.com") {
        return Platform::Bandcamp;
    }

    let path = parsed.path().to_ascii_lowercase();
    if path.starts_with("/track/") || path.starts_with("/album/") {
        return Platform::Bandcamp;
    }

    Platform::Unknown
}

pub fn parse_batch_input(input: &str, existing_jobs: &[DownloadJob]) -> Vec<DetectedLink> {
    let mut seen = HashSet::new();
    let mut results = Vec::new();

    for token in input.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let cleaned_tok = token
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == '<' || c == '>' || c == '(' || c == ')');
        if cleaned_tok.is_empty() {
            continue;
        }

        let candidate = if cleaned_tok.starts_with("http://") || cleaned_tok.starts_with("https://")
        {
            clean_url(cleaned_tok)
        } else if cleaned_tok.contains("youtube.com")
            || cleaned_tok.contains("youtu.be")
            || cleaned_tok.contains("soundcloud.com")
            || cleaned_tok.contains("bandcamp.com")
        {
            clean_url(&format!("https://{}", cleaned_tok))
        } else {
            continue;
        };

        if !seen.insert(candidate.clone()) {
            continue;
        }

        let platform = detect_platform(&candidate);
        let supported = platform != Platform::Unknown;

        // Pre-download duplicate guard: check if already downloaded and file still exists on disk
        let already_downloaded_path = existing_jobs
            .iter()
            .find(|j| j.status == JobStatus::Done && clean_url(&j.url) == candidate)
            .and_then(|j| j.output_path.as_ref())
            .filter(|p| Path::new(p).exists())
            .cloned();

        results.push(DetectedLink {
            url: candidate,
            platform,
            supported,
            already_downloaded_path,
        });
    }

    results
}

/// Fast oEmbed metadata preview (~150ms) before user hits Download.
pub async fn fetch_link_preview(client: &Client, url: &str) -> Option<LinkPreview> {
    let cleaned = clean_url(url);
    let platform = detect_platform(&cleaned);
    let encoded: String = url::form_urlencoded::byte_serialize(cleaned.as_bytes()).collect();

    let oembed_url = match platform {
        Platform::Youtube => format!("https://www.youtube.com/oembed?url={}&format=json", encoded),
        Platform::Soundcloud => format!("https://soundcloud.com/oembed?url={}&format=json", encoded),
        Platform::Bandcamp => return fetch_bandcamp_quick_preview(client, &cleaned).await,
        Platform::Unknown => return None,
    };

    let resp = client
        .get(&oembed_url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    let title = val.get("title").and_then(|v| v.as_str())?.trim().to_string();
    let author = val
        .get("author_name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string());
    let thumbnail = val
        .get("thumbnail_url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Some(LinkPreview {
        url: cleaned,
        platform,
        title,
        author,
        thumbnail,
    })
}

async fn fetch_bandcamp_quick_preview(client: &Client, url: &str) -> Option<LinkPreview> {
    let html = client
        .get(url)
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
        )
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;

    let title_re = regex::Regex::new(r#"property="og:title"\s+content="([^"]+)""#).ok()?;
    let img_re = regex::Regex::new(r#"property="og:image"\s+content="([^"]+)""#).ok()?;
    let title = html_escape::decode_html_entities(&title_re.captures(&html)?[1])
        .trim()
        .to_string();
    let thumbnail = img_re
        .captures(&html)
        .map(|c| html_escape::decode_html_entities(&c[1]).to_string());

    Some(LinkPreview {
        url: url.to_string(),
        platform: Platform::Bandcamp,
        title,
        author: None,
        thumbnail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_cleans_all_supported_platforms() {
        assert_eq!(
            detect_platform("https://www.youtube.com/watch?v=dQw4w9WgXcQ&si=abc123"),
            Platform::Youtube
        );
        assert_eq!(
            clean_url("https://youtu.be/dQw4w9WgXcQ?si=xyz&feature=shared"),
            "https://youtu.be/dQw4w9WgXcQ"
        );
        assert_eq!(
            detect_platform("https://music.youtube.com/watch?v=dQw4w9WgXcQ"),
            Platform::Youtube
        );
        assert_eq!(
            detect_platform("https://soundcloud.com/artist/track"),
            Platform::Soundcloud
        );
        assert_eq!(
            detect_platform("https://on.soundcloud.com/abc123"),
            Platform::Soundcloud
        );
        assert_eq!(
            detect_platform("https://artist.bandcamp.com/track/song"),
            Platform::Bandcamp
        );
        assert_eq!(
            detect_platform("https://music.customartist.com/album/ep"),
            Platform::Bandcamp
        );
        assert_eq!(
            detect_platform("https://example.com/file.mp3"),
            Platform::Unknown
        );
    }
}
