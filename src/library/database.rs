use csv::ReaderBuilder;
use serde::Serialize;
use std::path::PathBuf;

use crate::proton::installed;

#[derive(Serialize, Clone, Default)]
pub(crate) struct Match {
    pub(crate) title: String,
    pub(crate) store: String,
    pub(crate) umu_id: String,
    pub(crate) acronym: String,
}

pub(crate) fn database_file() -> Option<PathBuf> {
    let path = installed()?.join("protonfixes").join("umu-database.csv");
    path.is_file().then_some(path)
}

fn normalise(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(crate) fn entries() -> Vec<Match> {
    let Some(path) = database_file() else {
        return Vec::new();
    };
    let Ok(mut reader) = ReaderBuilder::new().flexible(true).from_path(path) else {
        return Vec::new();
    };

    reader
        .records()
        .flatten()
        .filter_map(|row| {
            let umu_id = row.get(3)?.trim();
            if umu_id.is_empty() {
                return None;
            }
            Some(Match {
                title: row.get(0)?.trim().to_string(),
                store: row.get(1)?.trim().to_string(),
                umu_id: umu_id.to_string(),
                acronym: row.get(4).unwrap_or_default().trim().to_string(),
            })
        })
        .collect()
}

pub(crate) fn lookup(needle: &str) -> Option<Match> {
    let needle = normalise(needle);
    if needle.is_empty() {
        return None;
    }
    let all = entries();

    if let Some(hit) = all.iter().find(|m| normalise(&m.title) == needle) {
        return Some(hit.clone());
    }
    if let Some(hit) = all
        .iter()
        .find(|m| !m.acronym.is_empty() && normalise(&m.acronym) == needle)
    {
        return Some(hit.clone());
    }
    all.iter()
        .filter(|m| {
            let title = normalise(&m.title);
            title.len() > 3 && (needle.contains(&title) || title.contains(&needle))
        })
        .max_by_key(|m| normalise(&m.title).len())
        .cloned()
}

pub(crate) fn search(needle: &str, limit: usize) -> Vec<Match> {
    let needle = normalise(needle);
    if needle.len() < 2 {
        return Vec::new();
    }
    let mut hits: Vec<Match> = entries()
        .into_iter()
        .filter(|m| normalise(&m.title).contains(&needle))
        .collect();
    hits.sort_by_key(|m| m.title.len());
    hits.truncate(limit);
    hits
}
