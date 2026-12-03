//! Links rápidos e trechos de texto do Spotlight, armazenados localmente.

mod editor;

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

pub(super) use editor::show as edit;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Link,
    Snippet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub kind: Kind,
    pub key: String,
    pub title: String,
    pub value: String,
}

pub(super) struct Query<'a> {
    pub kind: Kind,
    pub text: &'a str,
    pub alias: Option<Entry>,
}

pub(super) fn query<'a>(input: &'a str, entries: &[Entry]) -> Option<Query<'a>> {
    let input = input.trim_start();
    let (first, text) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    let first = first.to_ascii_lowercase();
    let text = text.trim();
    let kind = match first.as_str() {
        "links" | "liens" => Kind::Link,
        "snippets" | "trechos" | "extraits" => Kind::Snippet,
        _ => {
            let alias = entries
                .iter()
                .find(|entry| entry.kind == Kind::Link && entry.key == first)?
                .clone();
            return Some(Query {
                kind: Kind::Link,
                text,
                alias: Some(alias),
            });
        }
    };
    Some(Query {
        kind,
        text,
        alias: None,
    })
}

fn path() -> std::path::PathBuf {
    comum::data_path("spotlight-library.txt")
}

pub(super) fn load() -> Vec<Entry> {
    read(&path())
}

fn read(path: &Path) -> Vec<Entry> {
    comum::ajustes::ler(path)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(key, value)| {
            let (kind, key) = key.split_once('.')?;
            let kind = match kind {
                "link" => Kind::Link,
                "snippet" => Kind::Snippet,
                _ => return None,
            };
            let (title, value) = value.split_once('|')?;
            let entry = Entry {
                kind,
                key: key.to_string(),
                title: decode(title)?,
                value: decode(value)?,
            };
            validate(&entry).is_ok().then_some(entry)
        })
        .collect()
}

fn write(path: &Path, entries: &[Entry]) -> io::Result<()> {
    let pairs = entries
        .iter()
        .map(|entry| {
            let kind = if entry.kind == Kind::Link {
                "link"
            } else {
                "snippet"
            };
            (
                format!("{kind}.{}", entry.key),
                format!("{}|{}", escape(&entry.title), escape(&entry.value)),
            )
        })
        .collect::<BTreeMap<_, _>>();
    comum::ajustes::gravar(path, &pairs)
}

pub(super) fn upsert(entry: Entry, previous: Option<&Entry>) -> Result<(), &'static str> {
    upsert_at(&path(), entry, previous)
}

fn upsert_at(path: &Path, entry: Entry, previous: Option<&Entry>) -> Result<(), &'static str> {
    validate(&entry)?;
    let mut entries = read(path);
    if let Some(previous) = previous {
        entries.retain(|entry| entry.kind != previous.kind || entry.key != previous.key);
    }
    if entries
        .iter()
        .any(|old| old.kind == entry.kind && old.key == entry.key)
    {
        return Err("Já existe um item desse tipo com essa palavra-chave.");
    }
    entries.push(entry);
    write(path, &entries).map_err(|_| "Não foi possível salvar a biblioteca do Spotlight.")
}

pub(super) fn remove(entry: &Entry) -> io::Result<()> {
    remove_at(&path(), entry)
}

fn remove_at(path: &Path, entry: &Entry) -> io::Result<()> {
    let mut entries = read(path);
    entries.retain(|old| old.kind != entry.kind || old.key != entry.key);
    write(path, &entries)
}

fn validate(entry: &Entry) -> Result<(), &'static str> {
    if entry.title.trim().is_empty()
        || entry.title.chars().count() > 80
        || entry.title.contains(['\n', '\r'])
    {
        return Err("Digite um nome de até 80 caracteres.");
    }
    if entry.key.is_empty()
        || entry.key.len() > 24
        || !entry
            .key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err(
            "Use até 24 letras sem acento, números, hífens ou sublinhados na palavra-chave.",
        );
    }
    if matches!(
        entry.key.as_str(),
        "link" | "links" | "liens" | "snippets" | "extraits" | "trechos"
    ) || super::processes::query(&entry.key).is_some()
    {
        return Err("Essa palavra-chave já está reservada pelo Spotlight.");
    }
    if entry.value.trim().is_empty() || entry.value.len() > 48_000 || entry.value.contains('\0') {
        return Err("Digite um conteúdo de até 48 mil bytes.");
    }
    if entry.kind == Kind::Link && (entry.value.len() > 2048 || !valid_url(&entry.value)) {
        return Err("Use um endereço http:// ou https://. Coloque {query} depois do nome do site.");
    }
    Ok(())
}

fn valid_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    if rest
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '<' | '>'))
    {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', '{', '}']) {
        return false;
    }
    let ordinary = rest.replace("{query}", "");
    !ordinary.contains(['{', '}'])
}

pub(super) fn expand(entry: &Entry, query: &str) -> Option<String> {
    if entry.kind != Kind::Link || !valid_url(&entry.value) {
        return None;
    }
    Some(entry.value.replace("{query}", &escape(query)))
}

fn escape(value: &str) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            let _ = write!(output, "%{byte:02X}");
        }
    }
    output
}

fn decode(value: &str) -> Option<String> {
    let mut input = value.bytes();
    let mut output = Vec::new();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let first = (input.next()? as char).to_digit(16)? as u8;
            let second = (input.next()? as char).to_digit(16)? as u8;
            output.push(first * 16 + second);
        } else {
            output.push(byte);
        }
    }
    String::from_utf8(output).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_removes_multiline_snippets_and_links_outside_the_profile() {
        let unique = std::time::SystemTime::UNIX_EPOCH
            .elapsed()
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("wacos-spotlight-library-{unique}.txt"));
        let snippet = Entry {
            kind: Kind::Snippet,
            key: "bonjour".into(),
            title: "Accueil – Été".into(),
            value: "Bonjour,\r\n\r\nÀ bientôt | 50%  ".into(),
        };
        let mut link = Entry {
            kind: Kind::Link,
            key: "docs".into(),
            title: "Docs".into(),
            value: "https://example.test/search?q={query}".into(),
        };
        upsert_at(&path, snippet.clone(), None).unwrap();
        upsert_at(&path, link.clone(), None).unwrap();
        assert!(upsert_at(&path, link.clone(), None).is_err());
        let initial = link.clone();
        link.key = "wiki".into();
        upsert_at(&path, link.clone(), Some(&initial)).unwrap();
        let entries = read(&path);
        assert_eq!(entries, vec![link.clone(), snippet.clone()]);
        assert!(query("docs test", &entries).is_none());
        assert_eq!(
            query("WIKI actif", &entries).unwrap().alias,
            Some(link.clone())
        );
        assert_eq!(query("extraits été", &entries).unwrap().kind, Kind::Snippet);
        remove_at(&path, &snippet).unwrap();
        assert_eq!(read(&path), vec![link]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn expands_only_http_links_and_percent_encodes_query_data() {
        let mut link = Entry {
            kind: Kind::Link,
            key: "test".into(),
            title: "Test".into(),
            value: "https://example.test/{query}?s={query}".into(),
        };
        assert_eq!(expand(&link, "Été & util?/#").as_deref(),
            Some("https://example.test/%C3%89t%C3%A9%20%26%20util%3F%2F%23?s=%C3%89t%C3%A9%20%26%20util%3F%2F%23"));
        for invalid in [
            "file:///test",
            "javascript:alert(1)",
            "https://{query}/",
            "https://u@host/",
            "https://host/\n",
            "https://host/\\test",
        ] {
            link.value = invalid.into();
            assert!(validate(&link).is_err(), "{invalid}");
            assert!(expand(&link, "test").is_none());
        }
    }
}
