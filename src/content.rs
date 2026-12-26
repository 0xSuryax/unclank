//! The pages in content/ and the block of settings at the top of each.
use crate::config::{Config, parse_pairs};
use crate::links::locate;
use crate::util::{basename, day_number, encode, list, read};
use std::collections::HashMap;
use std::path::Path;

const KEYS: [&str; 16] = [
    "title",
    "date",
    "updated",
    "author",
    "description",
    "tags",
    "series",
    "part",
    "order",
    "image",
    "draft",
    "toc",
    "layout",
    "role",
    "avatar",
    "links",
];

pub struct Page {
    pub src: String,
    pub out: String,
    pub slug: String,
    pub body: String,
    /// Lines above the body, so errors name the right line of the file.
    pub offset: usize,
    pub fields: HashMap<String, String>,
    pub author_slugs: Vec<String>,
    pub authors: Vec<usize>,
    pub tags: Vec<String>,
    pub links: Vec<(String, String)>,
    pub draft: bool,
    pub part: u64,
    pub order: u64,
    /// Set on generated tag pages: the pages they list.
    pub listed: Option<Vec<usize>>,
}

impl Page {
    /// A setting from the top of the page, or "" when it has none.
    pub fn get(&self, key: &str) -> &str {
        self.fields.get(key).map_or("", String::as_str)
    }
    pub fn title(&self) -> &str {
        self.get("title")
    }
    pub fn is_home(&self) -> bool {
        self.out == "index.html"
    }
    /// A file named on the page, as a path inside content/.
    pub fn file(&self, url: &str) -> Option<String> {
        locate(&self.src, url)
    }

    pub fn generated(
        src: String,
        title: String,
        description: String,
        listed: Vec<usize>,
        keys: &[String],
    ) -> Page {
        let mut fields: HashMap<String, String> =
            keys.iter().map(|k| (k.clone(), String::new())).collect();
        fields.insert("title".into(), title);
        fields.insert("description".into(), description);
        Page {
            out: src.replace(".md", ".html"),
            slug: basename(&src).trim_end_matches(".md").into(),
            src,
            body: String::new(),
            offset: 0,
            fields,
            author_slugs: vec![],
            authors: vec![],
            tags: vec![],
            links: vec![],
            draft: false,
            part: 0,
            order: u64::MAX,
            listed: Some(listed),
        }
    }
}

/// Every setting a page may have on this site.
pub fn keys(cfg: &Config) -> Vec<String> {
    let mut keys: Vec<String> = KEYS.iter().map(std::string::ToString::to_string).collect();
    keys.extend(cfg.socials.iter().map(|s| s.key.clone()));
    keys.extend(list(cfg.site("fields")));
    keys
}

pub fn read_page(content: &Path, src: &str, cfg: &Config, keys: &[String]) -> (Page, Vec<String>) {
    let mut errors = Vec::new();
    let raw = read(&content.join(src)).unwrap_or_default();
    let mut head = "";
    let mut body = raw.as_str();
    if let Some(rest) = raw.strip_prefix("---\n") {
        if let Some(b) = rest.strip_prefix("---\n") {
            body = b;
        } else if let Some(end) = rest
            .find("\n---\n")
            .or_else(|| rest.strip_suffix("\n---").map(str::len))
        {
            head = &rest[..end];
            body = rest.get(end + 5..).unwrap_or("");
        }
    }
    let offset = raw[..raw.len() - body.len()].matches('\n').count();
    let mut fail = |line: Option<usize>, m: String| {
        errors.push(match line {
            Some(n) => format!("content/{src}:{}: {m}", n + 1),
            None => format!("content/{src}: {m}"),
        });
    };

    let mut fields: HashMap<String, String> =
        keys.iter().map(|k| (k.clone(), String::new())).collect();
    for (k, v, n) in parse_pairs(head, |n, m| fail(Some(n + 1), m)) {
        if !keys.contains(&k) {
            fail(
                Some(n + 1),
                format!("unknown key \"{k}\" (known: {})", keys.join(", ")),
            );
        }
        fields.insert(k, v);
    }
    let get = |k: &str| fields.get(k).map_or("", String::as_str);
    if get("title").is_empty() {
        fail(None, "\"title\" is required".into());
    }
    for k in ["date", "updated"] {
        if !get(k).is_empty() && day_number(get(k)).is_none() {
            fail(
                None,
                format!("{k} \"{}\" must be a real date, YYYY-MM-DD", get(k)),
            );
        }
    }
    for k in ["draft", "toc"] {
        if !["", "true", "false"].contains(&get(k)) {
            fail(None, format!("{k} must be true or false"));
        }
    }
    let mut number = |k: &str| match get(k) {
        "" => u64::MAX,
        v => v.parse().unwrap_or_else(|_| {
            fail(None, format!("{k} must be a whole number"));
            0
        }),
    };
    let (part, order) = (number("part"), number("order"));

    let mut links = Vec::new();
    for s in &cfg.socials {
        let value = get(&s.key);
        if value.is_empty() {
            continue;
        }
        if value.starts_with("https://") && !value.contains(char::is_whitespace) {
            links.push((s.name.clone(), value.to_string()));
            continue;
        }
        let handle = value.trim_start_matches('@');
        if handle.is_empty()
            || !handle
                .chars()
                .all(|c| c.is_alphanumeric() || "_.-".contains(c))
        {
            fail(
                None,
                format!(
                    "{}: expected a handle or a full https:// address, got \"{value}\"",
                    s.key
                ),
            );
        }
        links.push((
            s.name.clone(),
            s.address.replace("{handle}", &encode(handle)),
        ));
    }
    for l in list(get("links")) {
        match l.rsplit_once(char::is_whitespace) {
            Some((name, url))
                if ["https://", "http://", "mailto:"]
                    .iter()
                    .any(|p| url.starts_with(p)) =>
            {
                links.push((name.trim().into(), url.into()));
            }
            _ => fail(
                None,
                format!("links: expected \"Name https://address\", got \"{l}\""),
            ),
        }
    }
    let page = Page {
        src: src.into(),
        out: format!("{}.html", src.trim_end_matches(".md")),
        slug: basename(src).trim_end_matches(".md").into(),
        body: body.into(),
        offset,
        author_slugs: list(get("author")),
        authors: vec![],
        tags: list(get("tags")),
        links,
        draft: get("draft") == "true",
        part,
        order,
        listed: None,
        fields,
    };
    (page, errors)
}
