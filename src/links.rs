//! Internal links: finds the file each one means, and writes it relative (pages) or absolute (feeds).
use crate::util::{decode, dirname, encode, esc, join, unesc};
use regex::{Captures, Regex};
use std::collections::HashSet;
use std::sync::LazyLock;

/// Another site, or something that is not a file at all (mailto:, data:).
pub fn external(url: &str) -> bool {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([a-z][a-z0-9+.-]*:|//)").unwrap());
    RE.is_match(url)
}

/// A file named on a page, as a path inside content/. None for external addresses.
pub fn locate(src: &str, url: &str) -> Option<String> {
    if external(url) {
        return None;
    }
    let file = decode(url.split(['?', '#']).next().unwrap_or(""));
    Some(match file.strip_prefix('/') {
        Some(f) => join("", f),
        None => join(dirname(src), &file),
    })
}

pub struct Target {
    pub path: String,
    /// The ?query and #heading.
    pub rest: String,
    pub same_page: bool,
}

pub struct Links {
    pub base: String,
    /// The path part of the site's address, with a slash at both ends.
    pub base_path: String,
    pub outputs: HashSet<String>,
}

fn pretty(path: &str) -> &str {
    match path.strip_suffix("index.html") {
        Some(p) if p.is_empty() || p.ends_with('/') => p,
        _ => path,
    }
}

impl Links {
    pub fn new(url: &str, outputs: HashSet<String>) -> Links {
        let base = format!("{}/", url.trim_end_matches('/'));
        let after = base.find("://").map_or(0, |i| i + 3);
        let base_path = base[after..]
            .find('/')
            .map_or("/", |i| &base[after + i..])
            .to_string();
        Links {
            base,
            base_path,
            outputs,
        }
    }

    pub fn absolute(&self, path: &str) -> String {
        format!("{}{}", self.base, encode(pretty(path)))
    }

    pub fn resolve(&self, url: &str, from: &str) -> Option<Target> {
        if external(url) {
            return None;
        }
        let url = unesc(url);
        let cut = url.find(['?', '#']).unwrap_or(url.len());
        let (name, rest) = (&url[..cut], url[cut..].to_string());
        if name.is_empty() {
            return Some(Target {
                path: from.into(),
                rest,
                same_page: true,
            });
        }
        let name = decode(name);
        let mut path = match name.strip_prefix('/') {
            Some(p) => join("", p),
            None => join(dirname(from), &name),
        };
        if path.is_empty() || path.ends_with('/') {
            path.push_str("index.html");
        } else if let Some(p) = path.strip_suffix(".md") {
            path = format!("{p}.html");
        } else if !self.outputs.contains(&path)
            && self.outputs.contains(&format!("{path}/index.html"))
        {
            path.push_str("/index.html");
        }
        Some(Target {
            path,
            rest,
            same_page: false,
        })
    }

    /// Applies `f` to every internal address in href, src, poster and srcset.
    pub fn rewrite(&self, html: &str, from: &str, mut f: impl FnMut(&Target) -> String) -> String {
        static TAG: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"<[a-zA-Z][^>]*[\s](?:href|src|srcset|poster|HREF|SRC)=[^>]*>").unwrap()
        });
        static ATTR: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?i)(\s(href|src|poster|srcset)=)(?:"([^"]*)"|'([^']*)')"#).unwrap()
        });
        TAG.replace_all(html, |tag: &Captures| {
            ATTR.replace_all(&tag[0], |a: &Captures| {
                let value = a.get(3).or(a.get(4)).map_or("", |m| m.as_str());
                let mut one = |url: &str| {
                    self.resolve(url, from)
                        .map_or(url.to_string(), |t| esc(&f(&t)))
                };
                let value = if a[2].eq_ignore_ascii_case("srcset") {
                    value
                        .split(", ")
                        .map(|c| match c.trim().split_once(char::is_whitespace) {
                            Some((url, size)) => format!("{} {}", one(url), size.trim()),
                            None => one(c.trim()),
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    one(value)
                };
                // A quote inside single quotes would end the double-quoted value early.
                format!("{}\"{}\"", &a[1], value.replace('"', "&quot;"))
            })
            .into_owned()
        })
        .into_owned()
    }

    /// The address to write on page `from`, which is served at `from`'s own address.
    pub fn relative(&self, t: &Target, from: &str) -> String {
        if t.same_page {
            return t.rest.clone();
        }
        let to = pretty(&t.path);
        if from == "404.html" {
            return format!("{}{}{}", self.base_path, encode(to), t.rest);
        } // served at any depth
        let here: Vec<&str> = dirname(from).split('/').filter(|p| !p.is_empty()).collect();
        let there: Vec<&str> = to.split('/').collect();
        let shared = here
            .iter()
            .zip(&there[..there.len() - 1])
            .take_while(|(a, b)| a == b)
            .count();
        let rel = format!(
            "{}{}",
            "../".repeat(here.len() - shared),
            there[shared..].join("/")
        );
        format!(
            "{}{}",
            if rel.is_empty() {
                "./".into()
            } else {
                encode(&rel)
            },
            t.rest
        )
    }

    pub fn mark_current(&self, html: &str, page: &str) -> String {
        static A: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<a href="([^"]*)""#).unwrap());
        A.replace_all(html, |a: &Captures| match self.resolve(&a[1], page) {
            Some(t) if t.path == page => format!("{} aria-current=\"page\"", &a[0]),
            _ => a[0].to_string(),
        })
        .into_owned()
    }
}
