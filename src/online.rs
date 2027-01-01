//! Artist pictures and song details from Deezer and iTunes. Neither needs an account.

use std::{io::Read, time::Duration};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::{library::fold, tags};

pub fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("bassed")
        .build()
        .new_agent()
}

pub fn get(url: &str, query: &[(&str, &str)]) -> Result<Value> {
    agent()
        .get(url)
        .query_pairs(query.iter().copied())
        .call()
        .context("Couldn't reach the internet")?
        .body_mut()
        .read_json()
        .context("Got an unexpected answer")
}

pub fn download(url: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    agent()
        .get(url)
        .call()
        .context("Couldn't download the picture")?
        .body_mut()
        .as_reader()
        .take(20 << 20)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// A picture of the artist, ready for the cover store. None when Deezer doesn't know them.
pub fn artist_picture(name: &str) -> Result<Option<Vec<u8>>> {
    let found = get("https://api.deezer.com/search/artist", &[("q", name)])?;
    let wanted = fold(name);
    let url = found["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| fold(a["name"].as_str().unwrap_or_default()) == wanted)
        .filter_map(|a| a["picture_big"].as_str())
        // Without an id in the address it's only a grey placeholder.
        .find(|u| !u.contains("/artist//"));
    url.map(|u| tags::shrink_cover(&download(u)?)).transpose()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Match {
    pub source: &'static str,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub year: u16,
    pub track: u32,
    pub duration: f32,
    pub cover_url: String,
    /// Deezer only gives the year and track number separately.
    pub deezer_id: Option<u64>,
}

fn year(v: &Value) -> u16 {
    v.as_str().and_then(|s| s.get(..4)?.parse().ok()).unwrap_or(0)
}

fn itunes(term: &str) -> Result<Vec<Match>> {
    let found = get(
        "https://itunes.apple.com/search",
        &[("term", term), ("entity", "song"), ("limit", "10")],
    )?;
    Ok(found["results"].as_array().into_iter().flatten().map(from_itunes).collect())
}

fn from_itunes(r: &Value) -> Match {
    let text = |k: &str| r[k].as_str().unwrap_or_default().to_owned();
    Match {
        source: "iTunes",
        title: text("trackName"),
        artists: vec![text("artistName")],
        album: text("collectionName"),
        year: year(&r["releaseDate"]),
        track: r["trackNumber"].as_u64().unwrap_or(0) as u32,
        duration: r["trackTimeMillis"].as_f64().unwrap_or(0.0) as f32 / 1000.0,
        cover_url: text("artworkUrl100").replace("100x100", "600x600"),
        deezer_id: None,
    }
}

fn deezer(term: &str) -> Result<Vec<Match>> {
    let found = get("https://api.deezer.com/search", &[("q", term), ("limit", "10")])?;
    Ok(found["data"].as_array().into_iter().flatten().map(from_deezer).collect())
}

fn from_deezer(r: &Value) -> Match {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let mut artists: Vec<String> =
        r["contributors"].as_array().into_iter().flatten().map(|c| text(&c["name"])).collect();
    if artists.is_empty() {
        artists.push(text(&r["artist"]["name"]));
    }
    Match {
        source: "Deezer",
        title: text(&r["title"]),
        artists,
        album: text(&r["album"]["title"]),
        year: year(&r["release_date"]),
        track: r["track_position"].as_u64().unwrap_or(0) as u32,
        duration: r["duration"].as_f64().unwrap_or(0.0) as f32,
        cover_url: text(&r["album"]["cover_xl"]),
        deezer_id: r["id"].as_u64(),
    }
}

/// Asks both services; one of them failing is fine.
pub fn search(title: &str, artist: &str) -> Result<Vec<Match>> {
    let term = format!("{title} {artist}");
    let (a, b) = rayon::join(|| itunes(&term), || deezer(&term));
    match (a, b) {
        (Err(e), Err(_)) => Err(e),
        (a, b) => Ok(a.into_iter().chain(b).flatten().collect()),
    }
}

/// Fills in what the search result left out, and downloads the cover.
pub fn details(mut m: Match) -> Result<(Match, Option<Vec<u8>>)> {
    if let Some(id) = m.deezer_id {
        m = from_deezer(&get(&format!("https://api.deezer.com/track/{id}"), &[])?);
    }
    let cover = if m.cover_url.starts_with("https://") {
        download(&m.cover_url).inspect_err(|e| log::warn!("{e:#}")).ok()
    } else {
        None
    };
    Ok((m, cover))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the internet: cargo test -- --ignored
    #[test]
    #[ignore]
    fn services_still_answer() {
        let found = search("Runaway", "Kanye West").unwrap();
        for source in ["iTunes", "Deezer"] {
            let m = found.iter().find(|m| m.source == source).expect(source).clone();
            let (m, cover) = details(m).unwrap();
            assert!(m.year > 1990 && m.track > 0 && !m.album.is_empty(), "{m:?}");
            tags::shrink_cover(&cover.unwrap()).unwrap();
        }
        assert!(artist_picture("Kanye West").unwrap().is_some());
        assert!(artist_picture("qzxv no such artist 7391").unwrap().is_none());
    }
}
