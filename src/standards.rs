//! What Lighthouse looks for and a static page can get wrong, checked on every page at every build.
//! It does not replace Lighthouse, which also measures the page in a real browser.
use crate::config::Config;
use crate::links::Links;
use crate::util::unesc;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// The #rrggbb colours in a value: one, or two for light-dark(a, b).
pub fn colours(value: &str) -> Vec<[u8; 3]> {
    static HEX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"#([0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3})\b").unwrap());
    HEX.captures_iter(value)
        .filter_map(|c| {
            let h = if c[1].len() == 3 {
                c[1].chars().flat_map(|x| [x, x]).collect()
            } else {
                c[1].to_string()
            };
            let part = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
            (h.len() == 6).then_some([part(0)?, part(2)?, part(4)?]) // see-through colours depend on what is behind them
        })
        .collect()
}

fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let light = |c: [u8; 3]| {
        let f = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Text colours in config/theme.cfg have to be readable on the background: 4.5 to 1.
pub fn theme(cfg: &Config) -> Vec<String> {
    let mut found = Vec::new();
    if cfg.site("css").is_empty() {
        return found;
    }
    let get = |k: &str| cfg.theme(k).map(colours).unwrap_or_default();
    for (behind, texts) in [
        ("bg", &["text", "link", "accent", "muted"][..]),
        ("panel", &["text", "link", "accent", "muted"]),
        ("inline-code", &["text"]),
    ] {
        let behind_colours = get(behind);
        for text in texts {
            for (i, colour) in get(text).iter().enumerate() {
                let Some(b) = behind_colours.get(i).or(behind_colours.first()) else {
                    continue;
                };
                let c = contrast(*colour, *b);
                if c < 4.5 {
                    found.push(format!("config/theme.cfg: \"{text}\" on \"{behind}\" has a contrast of {:.1}; it needs 4.5 to be readable", (c * 10.0).floor() / 10.0));
                }
            }
        }
    }
    found
}

pub fn page(
    html: &str,
    out: &str,
    links: &Links,
    sizes: &HashMap<&str, u64>,
    budget: u64,
) -> Vec<String> {
    static HIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").unwrap());
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<([a-zA-Z][a-zA-Z0-9]*)((?:[^>]*\s)?[^>]*)>").unwrap());
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<a(\s[^>]*)>(.*?)</a>").unwrap());
    static STRIP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
    static ALT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\salt="[^"]+""#).unwrap());
    static FACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@font-face\s*\{[^}]*\}").unwrap());
    let html = HIDE.replace_all(html, "");
    let mut found: Vec<String> = Vec::new();
    let head_end = html.find("</head>").unwrap_or(0);
    let mut loads: HashSet<String> = HashSet::new();
    let (mut has_lang, mut has_viewport, mut has_description, mut heading, mut first_image) =
        (false, false, false, 0, None);
    for t in TAG.captures_iter(&html) {
        let name = t[1].to_ascii_lowercase();
        let raw = t.get(2).map_or("", |m| m.as_str());
        let value = |k: &str| attr(raw, k);
        let local = |url: &str| links.resolve(url, out).map(|t| t.path);
        match name.as_str() {
            "html" => has_lang = value("lang").is_some_and(|v| !v.is_empty()),
            "meta" if value("name").as_deref() == Some("viewport") => {
                has_viewport = true;
                if value("content").is_some_and(|c| {
                    c.contains("user-scalable=no") || c.contains("maximum-scale=1")
                }) {
                    found.push("the viewport stops readers from zooming in".into());
                }
            }
            "meta" if value("name").as_deref() == Some("description") => {
                has_description = value("content").is_some_and(|v| !v.is_empty());
            }
            "img" => {
                let src = value("src").unwrap_or_default();
                if value("alt").is_none() {
                    found.push(format!("image without alt text: {src}"));
                }
                if value("width").is_none() || value("height").is_none() {
                    found.push(format!(
                        "image without width and height, so the page jumps as it loads: {src}"
                    ));
                }
                if value("loading").as_deref() != Some("lazy") {
                    // Phones pick a middle size; count the one meant for a 2x screen at most.
                    if let Some(p) = local(&src) {
                        first_image.get_or_insert(p.clone());
                        loads.insert(p);
                    }
                }
            }
            "iframe" if value("title").is_none_or(|v| v.is_empty()) => found.push(format!(
                "embedded page without a title: {}",
                value("src").unwrap_or_default()
            )),
            "script" if value("src").is_some() => {
                let src = value("src").unwrap();
                if t.get(0).unwrap().start() < head_end
                    && value("async").is_none()
                    && value("defer").is_none()
                    && value("type").as_deref() != Some("module")
                {
                    found.push(format!(
                        "script blocks the page from showing; add defer: {src}"
                    ));
                }
                loads.extend(local(&src));
            }
            "link" if value("rel").as_deref() == Some("stylesheet") => {
                let href = value("href").unwrap_or_default();
                match local(&href) {
                    Some(p) => {
                        loads.insert(p);
                    }
                    None => found.push(format!(
                        "stylesheet from another site delays the page: {href}"
                    )),
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = name.as_bytes()[1] - b'0';
                if level > heading + 1 && heading > 0 {
                    found.push(format!(
                        "a level {level} heading follows a level {heading} one; do not skip levels"
                    ));
                }
                heading = level;
            }
            _ => {}
        }
    }
    if !has_lang {
        found.push("<html> has no lang".into());
    }
    if !has_viewport {
        found.push("no viewport, so phones show a tiny desktop page".into());
    }
    if !has_description {
        found.push("no description; add one to the page, or to site.cfg for all".into());
    }
    if !html.contains("<title>") || html.contains("<title></title>") {
        found.push("no title".into());
    }
    if !html.to_ascii_lowercase().starts_with("<!doctype html>") {
        found.push("does not start with <!DOCTYPE html>".into());
    }
    for l in LINK.captures_iter(&html) {
        let text = STRIP.replace_all(&l[2], "");
        let text = text.trim().to_lowercase();
        let href = attr(&l[1], "href").unwrap_or_default();
        if href.is_empty() {
            continue;
        }
        if text.is_empty() && !ALT.is_match(&l[2]) && attr(&l[1], "aria-label").is_none() {
            found.push(format!("link without text: {href}"));
        }
        if [
            "click here",
            "click this",
            "go",
            "here",
            "information",
            "learn more",
            "more",
            "more info",
            "more information",
            "right here",
            "read more",
            "see more",
            "start",
            "this",
        ]
        .contains(&text.as_str())
            && !href.starts_with('#')
        {
            found.push(format!(
                "\"{text}\" does not say where the link leads: {href}"
            ));
        }
    }
    let style = html
        .find("<style>")
        .and_then(|s| Some(&html[s..s + html[s..].find("</style>")?]))
        .unwrap_or("");
    for face in FACE.find_iter(style) {
        if !face.as_str().contains("font-display") {
            found.push("a font hides text until it loads; add font-display: swap".into());
        }
        for url in face
            .as_str()
            .split("url(")
            .skip(1)
            .filter_map(|u| u.split(')').next())
        {
            loads.extend(
                links
                    .resolve(url.trim_matches(['"', '\'']), out)
                    .map(|t| t.path),
            );
        }
    }
    let total = html.len() as u64
        + loads
            .iter()
            .filter_map(|f| sizes.get(f.as_str()))
            .sum::<u64>();
    if total > budget * 1024 {
        let mut big: Vec<(u64, &String)> = loads
            .iter()
            .filter_map(|f| Some((*sizes.get(f.as_str())?, f)))
            .collect();
        big.sort_by(|a, b| b.cmp(a));
        let top: Vec<String> = big
            .iter()
            .take(3)
            .map(|(n, f)| format!("{f} {} KB", n / 1024))
            .collect();
        found.push(format!(
            "loads {} KB up front; the limit is {budget} KB, page_budget in site.cfg (largest: {})",
            total / 1024,
            top.join(", ")
        ));
    }
    found
}

/// An attribute's value; "" when it has none.
fn attr(raw: &str, name: &str) -> Option<String> {
    static ATTR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"([a-zA-Z-]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?"#).unwrap()
    });
    ATTR.captures_iter(raw)
        .find(|c| c[1].eq_ignore_ascii_case(name))
        .map(|c| {
            unesc(
                c.get(2)
                    .or(c.get(3))
                    .or(c.get(4))
                    .map_or("", |m| m.as_str()),
            )
        })
}
