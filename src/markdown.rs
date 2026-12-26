//! Markdown -> HTML. Knows about media, code snippets and headings; nothing about the site.
use crate::config::Config;
use crate::template::{Map, Templates};
use crate::util::{basename, esc, extension, join, read, slugify};
use comrak::adapters::{HeadingAdapter, HeadingMeta};
use comrak::nodes::{Node, NodeHtmlBlock, NodeValue};
use comrak::{Arena, Options, options::Plugins, parse_document};
use regex::Regex;
use std::collections::HashSet;
use std::fmt::{self, Write};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

pub struct Heading {
    pub level: u8,
    pub id: String,
    pub text: String,
}

pub struct Env<'a> {
    pub cfg: &'a Config,
    pub templates: &'a Templates,
    /// The page's folder, inside `content`.
    pub dir: &'a str,
    pub content: &'a Path,
    /// Where finished highlighting is kept between builds.
    pub cache: &'a Path,
    /// (address, alternative text, may link to the full size) -> <img>
    pub image: &'a dyn Fn(&str, &str, bool) -> Option<String>,
    /// (message, line of the Markdown, from 1)
    pub error: &'a dyn Fn(String, usize),
}

/// Gives headings ids, and collects them for the table of contents.
#[derive(Default)]
struct Headings(Mutex<(HashSet<String>, Vec<Heading>)>);
impl HeadingAdapter for Headings {
    fn enter(&self, out: &mut dyn Write, h: &HeadingMeta) -> fmt::Result {
        let mut state = self.0.lock().unwrap();
        let base = slugify(&h.content);
        let mut id = base.clone();
        let mut n = 2;
        while !state.0.insert(id.clone()) {
            id = format!("{base}-{n}");
            n += 1;
        }
        write!(out, "<h{} id=\"{}\">", h.level, esc(&id))?;
        state.1.push(Heading {
            level: h.level,
            id,
            text: h.content.clone(),
        });
        Ok(())
    }
    fn exit(&self, out: &mut dyn Write, h: &HeadingMeta) -> fmt::Result {
        write!(out, "</h{}>", h.level)
    }
}

fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.table = true;
    o.extension.strikethrough = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    o.render.r#unsafe = true; // the site's own authors may write HTML
    o
}

fn plain(node: Node<'_>) -> String {
    let mut out = String::new();
    for n in node.descendants().skip(1) {
        match &n.data().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => out.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

pub fn render(source: &str, env: &Env) -> (String, Vec<Heading>) {
    let arena = Arena::new();
    let options = options();
    let root = parse_document(&arena, source, &options);
    let nodes: Vec<Node> = root.descendants().collect();
    for node in nodes {
        let line = node.data().sourcepos.start.line;
        let value = node.data().value.clone();
        match value {
            NodeValue::CodeBlock(c) if c.fenced => {
                let html = snippet(&c.info, &c.literal, env).unwrap_or_else(|e| {
                    (env.error)(e, line);
                    String::new()
                });
                node.data_mut().value = NodeValue::HtmlBlock(NodeHtmlBlock::new(html));
            }
            NodeValue::Image(link) => {
                let alt = plain(node);
                // An image alone in a paragraph becomes a block-level figure.
                let parent = node.parent().filter(|p| {
                    matches!(p.data().value, NodeValue::Paragraph)
                        && node.previous_sibling().is_none()
                        && node.next_sibling().is_none()
                });
                let html = media(&link.url, &link.title, &alt, parent.is_some(), env)
                    .unwrap_or_else(|e| {
                        (env.error)(e, line);
                        String::new()
                    });
                for child in node.children().collect::<Vec<_>>() {
                    child.detach();
                }
                match parent {
                    Some(p) => {
                        node.detach();
                        p.data_mut().value = NodeValue::HtmlBlock(NodeHtmlBlock::new(html));
                    }
                    None => node.data_mut().value = NodeValue::HtmlInline(html),
                }
            }
            _ => {}
        }
    }
    let headings = Headings::default();
    let mut plugins = Plugins::default();
    plugins.render.heading_adapter = Some(&headings);
    let mut html = String::with_capacity(source.len() * 2);
    comrak::format_html_with_plugins(root, &options, &mut html, &plugins)
        .expect("writing to memory");
    (html, headings.0.into_inner().unwrap().1)
}

/// One line of Markdown, without the paragraph around it.
fn inline(text: &str) -> String {
    let mut options = options();
    options.extension.footnotes = false;
    let html = comrak::markdown_to_html(text, &options);
    html.trim()
        .trim_start_matches("<p>")
        .trim_end_matches("</p>")
        .to_string()
}

fn media(url: &str, title: &str, alt: &str, figure: bool, env: &Env) -> Result<String, String> {
    let m = &env.cfg.media;
    let show = |name: &str, src: &str| {
        env.templates
            .render(
                &format!("media/{name}"),
                &[&Map(vec![("src", src.into()), ("alt", alt.into())])],
            )
            .map(|h| h.trim_end().to_string())
    };
    let ext = extension(url.split(['?', '#']).next().unwrap_or(""));
    let embed = m
        .embeds
        .iter()
        .find_map(|e| Some(e.to.replace("{id}", e.pattern.captures(url)?.get(1)?.as_str())));
    let html = if let Some(src) = embed {
        show("embed", &src)?
    } else if m.video.contains(&ext) {
        match url.strip_suffix("#loop") {
            Some(src) => show("loop", src)?,
            None => show("video", url)?,
        }
    } else if m.audio.contains(&ext) {
        show("audio", url)?
    } else {
        (env.image)(url, alt, figure)
            .unwrap_or_else(|| format!("<img src=\"{}\" alt=\"{}\">", esc(url), esc(alt)))
    };
    if !figure {
        return Ok(html);
    }
    let caption = if title.is_empty() {
        String::new()
    } else {
        inline(title)
    };
    env.templates.render(
        "media/figure",
        &[&Map(vec![
            ("media", html.into()),
            ("caption", caption.into()),
        ])],
    )
}

/// Line numbers such as "3,5-7".
fn ranges(spec: &str) -> Result<Vec<(usize, usize)>, String> {
    spec.split(',')
        .map(|part| {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            match (a.parse::<usize>(), b.parse::<usize>()) {
                (Ok(a), Ok(b)) if a >= 1 && b >= a => Ok((a, b)),
                _ => Err(format!("bad line range \"{spec}\"")),
            }
        })
        .collect()
}

/// ```c title="hook.c" file=hook.c lines=10-20 mark=3,5-7
fn snippet(info: &str, literal: &str, env: &Env) -> Result<String, String> {
    static OPTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"([^\s=]+)=(?:"([^"]*)"|(\S+))|(\S+)"#).unwrap());
    let info = info.trim();
    let first = info.split_whitespace().next().unwrap_or("");
    let lang = if first.contains('=') { "" } else { first };
    let (mut title, mut file, mut lines, mut mark) = (None, None, None, None);
    for m in OPTION.captures_iter(&info[lang.len()..]) {
        let value = m.get(2).or(m.get(3)).map(|v| v.as_str().to_string());
        match m.get(1).map_or("", |k| k.as_str()) {
            "title" => title = value,
            "file" => file = value,
            "lines" => lines = value,
            "mark" => mark = value,
            _ => {
                return Err(format!(
                    "unknown snippet option \"{}\" (known: title, file, lines, mark)",
                    m.get(1).or(m.get(4)).map_or("", |k| k.as_str())
                ));
            }
        }
    }
    let mut code = literal.to_string();
    if let Some(f) = &file {
        let path = match f.strip_prefix('/') {
            Some(f) => join("", f),
            None => join(env.dir, f),
        };
        if path.starts_with("..") {
            return Err(format!("snippet file \"{f}\" is outside content/"));
        }
        let full = env.content.join(&path);
        if let (Ok(real), Ok(content)) = (full.canonicalize(), env.content.canonicalize())
            && !real.starts_with(content)
        {
            return Err(format!("snippet file \"{f}\" is outside content/"));
        }
        code = read(&full).ok_or_else(|| format!("snippet file \"{f}\" not found"))?;
    }
    let mut code = code.strip_suffix('\n').unwrap_or(&code).to_string();
    let inside = |r: &[(usize, usize)], n: usize| r.iter().any(|(a, b)| (*a..=*b).contains(&n));
    if let Some(spec) = &lines {
        let keep = ranges(spec)?;
        let count = code.split('\n').count();
        if keep.iter().any(|(_, b)| *b > count) {
            return Err(format!("lines={spec}, but there are only {count} lines"));
        }
        code = code
            .split('\n')
            .enumerate()
            .filter(|(n, _)| inside(&keep, n + 1))
            .map(|(_, l)| l)
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut out = highlight_cached(&code, lang, env)?;
    if let Some(spec) = &mark {
        let marked = ranges(spec)?;
        for (n, line) in out.iter_mut().enumerate() {
            if inside(&marked, n + 1) {
                *line = format!("<mark>{line}</mark>");
            }
        }
    }
    let title = title
        .or_else(|| file.map(|f| basename(&f).to_string()))
        .unwrap_or_default();
    Ok(env
        .templates
        .render(
            "media/snippet",
            &[&Map(vec![
                ("code", out.join("\n").into()),
                ("title", title.into()),
            ])],
        )?
        .trim_end()
        .to_string())
}

/// The class for a piece of code: c comment, k keyword, f function, s string, n number, ins and del for diffs.
fn class_of(stack: &ScopeStack) -> Option<&'static str> {
    static CLASSES: LazyLock<Vec<(Scope, &str)>> = LazyLock::new(|| {
        [
            ("comment", "c"),
            ("string", "s"),
            ("constant.character", "s"),
            ("constant.numeric", "n"),
            ("constant.language", "n"),
            ("markup.inserted", "ins"),
            ("markup.deleted", "del"),
            ("keyword.operator", ""),
            ("keyword", "k"),
            ("storage", "k"),
            ("support.type", "k"),
            ("entity.name.tag", "k"),
            ("entity.name.function", "f"),
            ("support.function", "f"),
            ("variable.function", "f"),
        ]
        .iter()
        .map(|(s, c)| (Scope::new(s).unwrap(), *c))
        .collect()
    });
    stack
        .as_slice()
        .iter()
        .rev()
        .find_map(|scope| {
            CLASSES
                .iter()
                .find(|(prefix, _)| prefix.is_prefix_of(*scope))
                .map(|(_, c)| *c)
        })
        .filter(|c| !c.is_empty())
}

/// Loading the highlighter takes longer than building a small site, so unchanged code skips it.
fn highlight_cached(code: &str, lang: &str, env: &Env) -> Result<Vec<String>, String> {
    let lower = lang.to_lowercase();
    let name = env.cfg.languages.get(&lower).unwrap_or(&lower);
    if ["", "text", "txt", "plain", "plaintext"].contains(&name.as_str()) {
        return Ok(code.split('\n').map(esc).collect());
    }
    let mut hasher = DefaultHasher::new();
    (env!("CARGO_PKG_VERSION"), name, code).hash(&mut hasher);
    let file = env.cache.join(format!("code-{:016x}", hasher.finish()));
    // The code itself comes first in the file, so a clash of hashes cannot show the wrong snippet.
    let key = format!("{name}\n{code}\0");
    if let Some(html) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.strip_prefix(&key).map(String::from))
    {
        return Ok(html.split('\n').map(String::from).collect());
    }
    let lines = highlight(code, name).map_err(|e| e.replace("{lang}", lang))?;
    // Only a cache: if it cannot be written, the next build does the work again.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let tmp = env.cache.join(format!(
        "code-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(env.cache)
        .and_then(|()| std::fs::write(&tmp, format!("{key}{}", lines.join("\n"))))
        .and_then(|()| std::fs::rename(&tmp, &file));
    Ok(lines)
}

/// Highlighted code, one string per line.
fn highlight(code: &str, name: &str) -> Result<Vec<String>, String> {
    static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
    let syntax = SYNTAXES
        .find_syntax_by_token(name)
        .ok_or("unknown snippet language \"{lang}\" (use \"text\" for none)")?;
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut lines = Vec::new();
    for line in code.split('\n') {
        let full = format!("{line}\n");
        let ops = state
            .parse_line(&full, &SYNTAXES)
            .map_err(|e| format!("cannot highlight: {e}"))?;
        let mut out = String::new();
        let mut open: Option<&str> = None;
        let mut put = |text: &str, class: Option<&'static str>, out: &mut String| {
            if text.is_empty() {
                return;
            }
            // Spaces need no colour, so a run of one colour stays one span.
            let class = if text.trim().is_empty() { open } else { class };
            if class != open {
                if open.is_some() {
                    out.push_str("</span>");
                }
                if let Some(c) = class {
                    let _ = write!(out, "<span class=\"{c}\">");
                }
                open = class;
            }
            out.push_str(&esc(text));
        };
        let mut at = 0;
        for (i, op) in &ops {
            let end = (*i).min(line.len());
            if end > at {
                put(&line[at..end], class_of(&stack), &mut out);
                at = end;
            }
            stack
                .apply(op)
                .map_err(|e| format!("cannot highlight: {e}"))?;
        }
        put(&line[at..], class_of(&stack), &mut out);
        if open.is_some() {
            out.push_str("</span>");
        }
        lines.push(out);
    }
    Ok(lines)
}
