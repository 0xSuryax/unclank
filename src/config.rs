//! site.cfg and config/*.cfg: the built-in values, with the site's own laid over them.
use crate::files::{Files, built_in};
use crate::util::list;
use regex::Regex;
use std::collections::HashMap;

/// "key: value" lines, in order. A line starting with # is a comment.
pub fn parse_pairs(
    text: &str,
    mut fail: impl FnMut(usize, String),
) -> Vec<(String, String, usize)> {
    let mut out: Vec<(String, String, usize)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let pair = line.split_once(':').map(|(k, v)| (k.trim_end(), v.trim()));
        match pair {
            Some((k, v))
                if k.starts_with(|c: char| c.is_ascii_lowercase())
                    && k.chars().all(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || "_.-".contains(c)
                    }) =>
            {
                let quoted = v.len() >= 2
                    && (v.starts_with('"') && v.ends_with('"')
                        || v.starts_with('\'') && v.ends_with('\''));
                let v = if quoted && !v[1..v.len() - 1].contains(&v[..1]) {
                    &v[1..v.len() - 1]
                } else {
                    v
                };
                out.retain(|(key, _, _)| key != k);
                out.push((k.into(), v.into(), n));
            }
            _ => fail(n, format!("expected \"key: value\", got \"{line}\"")),
        }
    }
    out
}

pub struct Social {
    pub key: String,
    pub name: String,
    pub address: String,
}
pub struct Embed {
    pub pattern: Regex,
    pub to: String,
}
#[derive(Clone, Debug)]
pub struct Slot {
    pub widths: Vec<u32>,
    pub ratio: Option<f64>,
    pub sizes: Option<String>,
    pub eager: usize,
    pub animate: bool,
}

pub struct Media {
    pub video: Vec<String>,
    pub audio: Vec<String>,
    pub embeds: Vec<Embed>,
    pub slots: HashMap<String, Slot>,
    pub quality: f32,
    pub lossless_limit: f64,
    pub gif_warning: u64,
    pub preview_width: u32,
    pub column: u32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Standards {
    Enforce,
    Warn,
    Off,
}

pub struct Config {
    pub site: HashMap<String, String>,
    pub text: HashMap<String, String>,
    pub languages: HashMap<String, String>,
    pub theme: Vec<(String, String)>,
    pub socials: Vec<Social>,
    pub media: Media,
    pub layouts: HashMap<String, String>,
    pub toc_min: usize,
    pub summary_length: usize,
    pub port: u16,
    pub standards: Standards,
    pub page_budget: u64,
}

impl Config {
    pub fn site(&self, key: &str) -> &str {
        self.site.get(key).map_or("", String::as_str)
    }
    pub fn theme(&self, key: &str) -> Option<&str> {
        self.theme
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    pub fn fill(&self, key: &str, name: &str) -> String {
        self.text
            .get(key)
            .map_or(String::new(), |t| t.replace("{name}", name))
    }

    pub fn load(files: &Files) -> Result<Config, Vec<String>> {
        let mut errors = Vec::new();
        if files.own("site.cfg").is_none() {
            return Err(vec!["there is no site.cfg here; run this inside a site, or start one with: unclank init my-site".into()]);
        }
        let mut load = |name: &str| -> Vec<(String, String)> {
            let mut all: Vec<(String, String)> =
                parse_pairs(built_in(name).unwrap_or(""), |_, _| {})
                    .into_iter()
                    .map(|(k, v, _)| (k, v))
                    .collect();
            for (k, v, _) in parse_pairs(&files.own(name).unwrap_or_default(), |n, m| {
                errors.push(format!("{name}:{}: {m}", n + 1));
            }) {
                match all.iter_mut().find(|(key, _)| *key == k) {
                    Some(e) => e.1 = v,
                    None => all.push((k, v)),
                }
            }
            all
        };
        let site_pairs = load("site.cfg");
        let theme = load("config/theme.cfg");
        let text: HashMap<_, _> = load("config/text.cfg").into_iter().collect();
        let languages = load("config/code.cfg").into_iter().collect();
        let social_pairs = load("config/socials.cfg");
        let media_pairs = load("config/media.cfg");

        let mut layouts = HashMap::new();
        let mut site = HashMap::new();
        for (k, v) in site_pairs {
            if let Some(folder) = k.strip_prefix("layout.") {
                layouts.insert(folder.to_string(), v);
            } else if parse_pairs(built_in("site.cfg").unwrap(), |_, _| {})
                .iter()
                .any(|(key, _, _)| *key == k)
            {
                site.insert(k, v);
            } else {
                errors.push(format!(
                    "site.cfg: unknown setting \"{k}\" (all settings: unclank copy site.cfg)"
                ));
            }
        }
        for k in ["title", "url", "lang", "tags_folder"] {
            if site.get(k).is_none_or(|v: &String| v.is_empty()) {
                errors.push(format!("site.cfg: \"{k}\" is required"));
            }
        }
        let url = &site["url"];
        if !url.is_empty()
            && !Regex::new(r"^https?://[^/\s?#]+(/[^\s?#]*)?$")
                .unwrap()
                .is_match(url)
        {
            errors.push(format!("site.cfg: \"{url}\" is not a full address"));
        }
        let mut number = |file: &str, key: &str, value: &str| -> f64 {
            value
                .parse()
                .ok()
                .filter(|n: &f64| *n >= 0.0)
                .unwrap_or_else(|| {
                    errors.push(format!("{file}: \"{key}\" must be a number"));
                    0.0
                })
        };
        let mut site_number = |k: &str| number("site.cfg", k, &site[k]);
        let (toc_min, summary_length, port, page_budget) = (
            site_number("toc_min") as usize,
            site_number("summary_length") as usize,
            site_number("port") as u16,
            site_number("page_budget") as u64,
        );

        let get = |k: &str| {
            media_pairs
                .iter()
                .find(|(key, _)| key == k)
                .map_or("", |(_, v)| v.as_str())
        };
        let mut media = Media {
            video: list(get("video")),
            audio: list(get("audio")),
            embeds: vec![],
            slots: HashMap::new(),
            quality: number("config/media.cfg", "quality", get("quality")).clamp(1.0, 100.0) as f32,
            lossless_limit: number("config/media.cfg", "lossless_limit", get("lossless_limit")),
            gif_warning: number("config/media.cfg", "gif_warning", get("gif_warning")) as u64,
            preview_width: number("config/media.cfg", "preview_width", get("preview_width")) as u32,
            column: 0,
        };
        let standards = match site["standards"].as_str() {
            "enforce" => Standards::Enforce,
            "warn" => Standards::Warn,
            "off" => Standards::Off,
            v => {
                errors.push(format!(
                    "site.cfg: standards must be enforce, warn or off, not \"{v}\""
                ));
                Standards::Off
            }
        };
        for (k, v) in &theme {
            if v.contains([';', '{', '}', '<']) {
                errors.push(format!(
                    "config/theme.cfg: \"{k}\" cannot contain ; {{ }} or <"
                ));
            }
        }
        let column = theme
            .iter()
            .find(|(k, _)| k == "column")
            .and_then(|(_, v)| {
                v.strip_suffix("rem")
                    .and_then(|n| n.parse::<f64>().ok())
                    .map(|n| n * 16.0)
                    .or_else(|| v.strip_suffix("px").and_then(|n| n.parse().ok()))
            });
        match column {
            Some(c) => media.column = c as u32,
            None => errors.push("config/theme.cfg: \"column\" must be in rem or px".into()),
        }

        let mut socials = Vec::new();
        for (key, v) in social_pairs {
            match v.rsplit_once(char::is_whitespace) {
                _ if v.is_empty() => {} // switched off
                Some((name, address))
                    if address.starts_with("http") && address.contains("{handle}") =>
                {
                    socials.push(Social {
                        key,
                        name: name.trim().into(),
                        address: address.into(),
                    });
                }
                _ => errors.push(format!(
                    "config/socials.cfg: {key}: expected \"Label https://address/{{handle}}\""
                )),
            }
        }
        for (k, v) in &media_pairs {
            let mut bad = |m: String| errors.push(format!("config/media.cfg: {k}: {m}"));
            if k.starts_with("embed.") {
                if v.is_empty() {
                    continue;
                }
                let Some((from, to)) = v
                    .split_once(" -> ")
                    .filter(|(f, t)| f.contains("{id}") && t.contains("{id}"))
                else {
                    bad("expected \"https://page/{id} -> https://player/{id}\"".into());
                    continue;
                };
                let bare = from
                    .trim()
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .trim_start_matches("www.");
                let pattern = regex::escape(bare)
                    .replacen(r"\{id\}", r"([\w-]+)", 1)
                    .replacen(r"\?", r"\?(?:[^#]*&)?", 1);
                media.embeds.push(Embed {
                    pattern: Regex::new(&format!(r"^https?://(?:www\.)?{pattern}(?:[?&#].*)?$"))
                        .unwrap(),
                    to: to.trim().into(),
                });
            } else if let Some((name, option)) =
                k.strip_prefix("slot.").and_then(|k| k.split_once('.'))
            {
                let slot = media.slots.entry(name.into()).or_insert(Slot {
                    widths: vec![],
                    ratio: None,
                    sizes: None,
                    eager: 0,
                    animate: true,
                });
                match option {
                    "widths" => {
                        slot.widths = list(v)
                            .iter()
                            .filter_map(|w| w.parse().ok())
                            .filter(|w| *w > 0)
                            .collect();
                        slot.widths.sort_unstable();
                        if slot.widths.len() != list(v).len() || slot.widths.is_empty() {
                            bad("expected whole numbers separated by commas".into());
                        }
                    }
                    "ratio" => match v
                        .split_once('/')
                        .and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?))
                        .filter(|r| r.is_finite() && *r > 0.0)
                    {
                        Some(r) => slot.ratio = Some(r),
                        None => bad("expected a shape such as 16/9".into()),
                    },
                    "sizes" => {
                        let mut s = v.clone();
                        for (key, value) in &theme {
                            s = s.replace(&format!("{{{key}}}"), value);
                        }
                        if let Some(i) = s.find('{') {
                            bad(format!(
                                "{} is not in config/theme.cfg",
                                s[i..].split_inclusive('}').next().unwrap_or("")
                            ));
                        }
                        slot.sizes = Some(s);
                    }
                    "eager" => match v.parse() {
                        Ok(n) => slot.eager = n,
                        Err(_) => bad("expected a number".into()),
                    },
                    "animate" => slot.animate = v != "no",
                    _ => bad("unknown option (known: widths, ratio, sizes, eager, animate)".into()),
                }
            }
        }
        for (name, slot) in &media.slots {
            if slot.widths.is_empty() {
                errors.push(format!("config/media.cfg: slot.{name}.widths is required"));
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Config {
            site,
            text,
            languages,
            theme,
            socials,
            media,
            layouts,
            toc_min,
            summary_length,
            port,
            standards,
            page_budget,
        })
    }
}
