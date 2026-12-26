//! content/ + layout/ + config -> a folder of static HTML.
use crate::config::{Config, Standards};
use crate::content::{self, Page, read_page};
use crate::files::Files;
use crate::images::{self, Info, Kind, PageImages, Variant};
use crate::links::{Links, external};
use crate::markdown::{self, Env, Heading};
use crate::standards;
use crate::template::{Map, Scope, Templates, Val, map};
use crate::util::{
    decode, dirname, encode, esc, extension, list, par_map, read, rfc822, slugify, unesc, walk,
};
use regex::{Captures, Regex};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

const SIDECARS: [&str; 3] = ["nav", "footer", "template"];

pub struct Report {
    pub pages: usize,
    pub files: usize,
    pub drafts: usize,
    pub warnings: Vec<String>,
}

struct Group {
    id: String,
    name: String,
    pages: Vec<usize>,
}

/// Everything that is known before the first page is written.
struct Site<'a> {
    cfg: &'a Config,
    files: &'a Files,
    content: PathBuf,
    cache: PathBuf,
    pages: Vec<Page>,
    templates: Templates,
    assets: HashSet<String>,
    infos: HashMap<String, Info>,
    links: Links,
    tags: Vec<Group>,
    series: Vec<Group>,
    css: String,
    feeds: Vec<String>,
    drafts: bool,
}

/// What rendering one page leaves behind.
struct Output {
    html: String,
    body: String,
    refs: Vec<(String, String)>,
    variants: BTreeMap<String, Variant>,
    errors: Vec<String>,
}

#[derive(Default)]
struct State {
    images: RefCell<PageImages>,
    errors: RefCell<Vec<String>>,
}

fn by_order(pages: &[Page]) -> impl Fn(&usize, &usize) -> std::cmp::Ordering + '_ {
    |a, b| {
        let (a, b) = (&pages[*a], &pages[*b]);
        a.order
            .cmp(&b.order)
            .then_with(|| b.get("date").cmp(a.get("date")))
            .then_with(|| a.title().cmp(b.title()))
    }
}

fn group(pages: &[Page], keys: impl Fn(&Page) -> Vec<(String, String)>) -> Vec<Group> {
    let mut order: Vec<usize> = (0..pages.len()).collect();
    order.sort_by(by_order(pages));
    let mut groups: Vec<Group> = Vec::new();
    let mut index = HashMap::new();
    for i in order {
        for (id, name) in keys(&pages[i]) {
            let at = *index.entry(id.clone()).or_insert_with(|| {
                groups.push(Group {
                    id,
                    name,
                    pages: vec![],
                });
                groups.len() - 1
            });
            if groups[at].pages.last() != Some(&i) {
                groups[at].pages.push(i);
            }
        }
    }
    groups
}

// ---- what templates see

struct View<'a> {
    site: &'a Site<'a>,
    state: &'a State,
    page: &'a Page,
}

impl<'a> View<'a> {
    fn of(site: &'a Site<'a>, state: &'a State, page: &'a Page) -> Val<'a> {
        Val::Obj(Rc::new(View { site, state, page }))
    }
    fn picture(&self, url: &str) -> Val<'a> {
        if url.is_empty() {
            return "".into();
        }
        Val::Obj(Rc::new(Picture {
            site: self.site,
            state: self.state,
            src: self.page.src.clone(),
            url: url.into(),
        }))
    }
}

impl Scope for View<'_> {
    fn get(&self, key: &str) -> Option<Val<'_>> {
        let p = self.page;
        Some(match key {
            "href" => format!("/{}", encode(&p.src)).into(),
            "address" => self.site.links.absolute(&p.out).into(),
            "slug" => p.slug.as_str().into(),
            "draft" => p.draft.into(),
            "links" => Val::List(
                p.links
                    .iter()
                    .map(|(name, url)| {
                        map(vec![
                            ("name", name.as_str().into()),
                            ("url", url.as_str().into()),
                        ])
                    })
                    .collect(),
            ),
            "authors" => Val::List(
                p.authors
                    .iter()
                    .map(|a| View::of(self.site, self.state, &self.site.pages[*a]))
                    .collect(),
            ),
            "tags" => Val::List(
                p.tags
                    .iter()
                    .map(|t| {
                        map(vec![
                            ("name", t.as_str().into()),
                            ("href", self.site.tag_href(&slugify(t)).into()),
                        ])
                    })
                    .collect(),
            ),
            "has_byline" => (!p.authors.is_empty()
                || !p.tags.is_empty()
                || !p.get("updated").is_empty()
                || p.draft)
                .into(),
            "image" | "avatar" => self.picture(p.get(key)),
            "date_rfc822" => rfc822(p.get("date")).into(),
            "modified" => if p.get("updated").is_empty() {
                p.get("date")
            } else {
                p.get("updated")
            }
            .into(),
            _ => p.fields.get(key)?.as_str().into(),
        })
    }
}

/// {{{image.card}}}: the picture, prepared for the slot of that name in config/media.cfg.
struct Picture<'a> {
    site: &'a Site<'a>,
    state: &'a State,
    src: String,
    url: String,
}
impl Scope for Picture<'_> {
    fn get(&self, slot: &str) -> Option<Val<'_>> {
        let media = &self.site.cfg.media;
        media.slots.get(slot)?;
        let file = crate::links::locate(&self.src, &self.url);
        let tag = file.as_ref().and_then(|f| {
            self.state
                .images
                .borrow_mut()
                .tag(&self.site.infos, media, f, slot, "", false)
        });
        let as_is = || {
            format!(
                "<img src=\"{}\" alt=\"\">",
                esc(&file.map_or(self.url.clone(), |f| format!("/{}", encode(&f))))
            )
        };
        Some(tag.unwrap_or_else(as_is).into())
    }
}

/// What a block in layout/blocks/ can list.
struct BlockScope<'a> {
    site: &'a Site<'a>,
    state: &'a State,
    call: String,
    dir: Option<String>,
    limit: usize,
    level: &'static str,
}
impl Scope for BlockScope<'_> {
    fn get(&self, key: &str) -> Option<Val<'_>> {
        let views = |ids: &[usize]| {
            Val::List(
                ids.iter()
                    .map(|i| View::of(self.site, self.state, &self.site.pages[*i]))
                    .collect(),
            )
        };
        Some(match key {
            "level" => self.level.into(),
            "items" => match &self.dir {
                Some(d) => views(
                    &self
                        .site
                        .folder(d)
                        .into_iter()
                        .take(self.limit)
                        .collect::<Vec<_>>(),
                ),
                None => Val::Error(format!(
                    "{{{{{0}}}}} needs a folder, as in {{{{{0} posts}}}}",
                    self.call
                )),
            },
            "tags" => Val::List(
                self.site
                    .tags
                    .iter()
                    .take(self.limit)
                    .map(|g| {
                        map(vec![
                            ("name", g.name.as_str().into()),
                            ("href", self.site.tag_href(&g.id).into()),
                            ("items", views(&g.pages)),
                        ])
                    })
                    .collect(),
            ),
            "series" => Val::List(
                self.site
                    .series
                    .iter()
                    .take(self.limit)
                    .map(|g| {
                        map(vec![
                            ("name", g.name.as_str().into()),
                            ("items", views(&g.pages)),
                        ])
                    })
                    .collect(),
            ),
            _ => return None,
        })
    }
}

impl<'a> Site<'a> {
    fn tag_href(&self, id: &str) -> String {
        format!("/{}/{}.html", self.cfg.site("tags_folder"), encode(id))
    }

    fn folder(&self, dir: &str) -> Vec<usize> {
        let (prefix, index) = (format!("{dir}/"), format!("{dir}/index.md"));
        let mut ids: Vec<usize> = (0..self.pages.len())
            .filter(|i| {
                self.pages[*i].listed.is_none()
                    && self.pages[*i].src.starts_with(&prefix)
                    && self.pages[*i].src != index
            })
            .collect();
        ids.sort_by(by_order(&self.pages));
        ids
    }

    fn is_author(&self, p: &Page) -> bool {
        let folder = self.cfg.site("author_folder");
        !folder.is_empty() && dirname(&p.src) == folder && p.slug != "index"
    }

    /// {{name folder limit}} alone on a line of a page runs layout/blocks/name.html.
    fn block(
        &'a self,
        state: &'a State,
        name: &str,
        args: &str,
        level: &'static str,
    ) -> Result<String, String> {
        if !self.templates.has(&format!("blocks/{name}")) {
            return Err(format!(
                "unknown block {{{{{name}}}}} (known: {})",
                self.templates.names("blocks")
            ));
        }
        let (mut dir, mut limit) = (None, usize::MAX);
        for a in args.split_whitespace() {
            match a.parse() {
                Ok(n) => limit = n,
                Err(_) => dir = Some(a.trim_matches('/').to_string()),
            }
        }
        if let Some(d) = &dir
            && !self.content.join(d).is_dir()
        {
            return Err(format!("{{{{{name}{args}}}}}: no folder content/{d}"));
        }
        let scope = BlockScope {
            site: self,
            state,
            call: name.into(),
            dir,
            limit,
            level,
        };
        self.templates
            .render(&format!("blocks/{name}"), &[&self.globals(), &scope])
            .map(|h| h.trim_end().to_string())
    }

    fn globals(&self) -> Map<'_> {
        Map(vec![
            ("site", Val::Obj(Rc::new(&self.cfg.site))),
            ("t", Val::Obj(Rc::new(&self.cfg.text))),
        ])
    }

    fn contents(&self, p: &Page, headings: &[Heading]) -> Val<'static> {
        let hs: Vec<&Heading> = headings
            .iter()
            .filter(|h| h.level == 2 || h.level == 3)
            .collect();
        let wanted = match p.get("toc") {
            "true" => true,
            "false" => false,
            _ => self.cfg.toc_min > 0 && hs.len() >= self.cfg.toc_min,
        };
        if !wanted {
            return Val::List(vec![]);
        }
        let mut tree: Vec<(&Heading, Vec<&Heading>)> = Vec::new();
        for h in hs {
            match tree.last_mut() {
                Some(last) if h.level == 3 => last.1.push(h),
                _ => tree.push((h, vec![])),
            }
        }
        let item = |h: &Heading, children: Vec<Val<'static>>| {
            map(vec![
                ("id", h.id.clone().into()),
                ("text", h.text.clone().into()),
                ("children", Val::List(children)),
            ])
        };
        Val::List(
            tree.into_iter()
                .map(|(h, inner)| item(h, inner.into_iter().map(|c| item(c, vec![])).collect()))
                .collect(),
        )
    }

    /// The first paragraph as plain text, for pages without a description.
    fn summarise(&self, html: &str) -> String {
        static P: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<p>(.*?)</p>").unwrap());
        static TAG: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?s)<sup.*?</sup>|<[^>]+>").unwrap());
        let Some(first) = P.captures_iter(html).find(|c| !c[1].starts_with("{{")) else {
            return String::new();
        };
        let text = unesc(&TAG.replace_all(&first[1], ""))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.chars().count() <= self.cfg.summary_length {
            return text;
        }
        let cut: String = text.chars().take(self.cfg.summary_length).collect();
        format!(
            "{}...",
            cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a)
        )
    }

    fn render(&self, p: &Page) -> Output {
        let state = State::default();
        let (html, body, refs) = self.render_in(p, &state);
        Output {
            html,
            body,
            refs,
            variants: state.images.into_inner().variants,
            errors: state.errors.into_inner(),
        }
    }

    fn render_in(&self, p: &Page, state: &State) -> (String, String, Vec<(String, String)>) {
        let fail = |m: String| {
            state.errors.borrow_mut().push(if m.starts_with("layout/") {
                m
            } else {
                format!("content/{}: {m}", p.src)
            });
        };
        let media = &self.cfg.media;
        // Shorten the borrow so blocks can use this page's own state.
        let site: &Site = self;

        let env = Env {
            cfg: self.cfg,
            templates: &self.templates,
            dir: dirname(&p.src),
            content: &self.content,
            cache: &self.cache,
            image: &|url, slot, alt, zoom| {
                state
                    .images
                    .borrow_mut()
                    .tag(&self.infos, media, &p.file(url)?, slot, alt, zoom)
            },
            error: &|m, line| {
                state.errors.borrow_mut().push(format!(
                    "content/{}:{}: {m}",
                    p.src,
                    line + p.offset
                ));
            },
        };
        let (html, headings) = markdown::render(&p.body, &env);
        static BLOCK: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"<p>\{\{\s*([\w-]+)([^}]*)\}\}</p>").unwrap());
        // Headings in a block sit one level below the heading above it.
        let body = BLOCK
            .replace_all(&html, |c: &Captures| {
                let level = if html[..c.get(0).unwrap().start()].contains("<h2") {
                    "3"
                } else {
                    "2"
                };
                site.block(state, &c[1], &c[2], level).unwrap_or_else(|e| {
                    fail(e);
                    String::new()
                })
            })
            .into_owned();

        let is_author = self.is_author(p);
        let home = p.is_home();
        // The nearest folder with a design of its own; the folder's index page is not one of its entries.
        let folder = self
            .cfg
            .layouts
            .iter()
            .filter(|(f, _)| {
                p.src.starts_with(&format!("{f}/")) && p.src != format!("{f}/index.md")
            })
            .max_by_key(|(f, _)| f.len())
            .map(|(_, l)| l);
        let layout = match p.get("layout") {
            "" if p.listed.is_some() => "tag",
            "" if home => "home",
            "" if folder.is_some() => folder.unwrap(),
            "" if is_author => "author",
            "" if !p.get("date").is_empty() => "article",
            "" => "page",
            l => l,
        };
        let description = p.get("description");
        let summary = if description.is_empty() {
            let first = if home {
                String::new()
            } else {
                self.summarise(&html)
            };
            let fallback = if is_author {
                self.cfg.fill("author_description", p.title())
            } else {
                self.cfg.site("description").to_string()
            };
            if first.is_empty() { fallback } else { first }
        } else {
            description.to_string()
        };
        let items: Vec<usize> = match &p.listed {
            Some(l) => l.clone(),
            None if is_author => {
                let mut l: Vec<usize> = (0..self.pages.len())
                    .filter(|i| {
                        self.pages[*i]
                            .authors
                            .iter()
                            .any(|a| self.pages[*a].src == p.src)
                    })
                    .collect();
                l.sort_by(by_order(&self.pages));
                l
            }
            None => vec![],
        };
        let parts = self
            .series
            .iter()
            .find(|s| s.name == p.get("series"))
            .map_or(&[][..], |s| &s.pages);
        let scope = Map(vec![
            ("body", body.as_str().into()),
            ("summary", summary.into()),
            ("level", if is_author { "3" } else { "2" }.into()),
            ("toc", self.contents(p, &headings)),
            (
                "items",
                Val::List(
                    items
                        .iter()
                        .map(|i| View::of(site, state, &site.pages[*i]))
                        .collect(),
                ),
            ),
            (
                "series_parts",
                Val::List(if parts.len() < 2 {
                    vec![]
                } else {
                    parts
                        .iter()
                        .map(|i| &self.pages[*i])
                        .map(|x| {
                            map(vec![
                                ("title", x.title().into()),
                                ("href", format!("/{}", encode(&x.src)).into()),
                                ("current", (x.src == p.src).into()),
                            ])
                        })
                        .collect()
                }),
            ),
        ]);
        let globals = self.globals();
        let view = View {
            site,
            state,
            page: p,
        };
        if !self.templates.has(&format!("pages/{layout}")) {
            fail(format!(
                "no layout/pages/{layout}.html (known: {})",
                self.templates.names("pages")
            ));
            return Default::default();
        }
        let content = self
            .templates
            .render(&format!("pages/{layout}"), &[&globals, &view, &scope])
            .unwrap_or_else(|e| {
                fail(e);
                String::new()
            });

        // A page can have its own nav, footer, template and stylesheet beside it: about.nav, about.css.
        let beside = |ext: &str| format!("{}.{ext}", p.src.trim_end_matches(".md"));
        let frame = |name: &str| {
            let text = read(&self.content.join(beside(name)))
                .or_else(|| self.files.own(&format!("layout/{name}.md")))
                .unwrap_or_default();
            if text.trim().is_empty() {
                return String::new();
            }
            let env = Env {
                image: &|_, _, _, _| None,
                error: &|m, _| fail(format!("{name}: {m}")),
                dir: "",
                ..env
            };
            markdown::render(&text, &env).0
        };
        let mut refs = Vec::new();
        let mut preview = String::new();
        if !p.get("image").is_empty() {
            preview = match p.file(p.get("image")) {
                None => p.get("image").into(),
                Some(file) => {
                    let target = state
                        .images
                        .borrow_mut()
                        .preview(&self.infos, media, &file)
                        .unwrap_or(file);
                    refs.push((target.clone(), String::new()));
                    self.links.absolute(&target)
                }
            };
        }
        let has = |f: &str| self.assets.contains(f);
        let icon = ["favicon.svg", "favicon.png", "favicon.ico"]
            .into_iter()
            .find(|f| has(f))
            .unwrap_or("");
        let outer = Map(vec![
            ("home", home.into()),
            ("content", content.trim_end().into()),
            ("css", self.css.as_str().into()),
            ("preview", preview.into()),
            ("nav", self.links.mark_current(&frame("nav"), &p.out).into()),
            ("footer", frame("footer").into()),
            (
                "favicon",
                if icon.is_empty() {
                    String::new()
                } else {
                    format!("/{icon}")
                }
                .into(),
            ),
            (
                "page_css",
                if has(&beside("css")) {
                    format!("/{}", encode(&beside("css")))
                } else {
                    String::new()
                }
                .into(),
            ),
            (
                "feeds",
                Val::List(
                    self.feeds
                        .iter()
                        .map(|f| format!("/{}/feed.xml", encode(f)).into())
                        .collect(),
                ),
            ),
        ]);
        let scopes: [&dyn Scope; 4] = [&globals, &view, &scope, &outer];
        let html = match read(&self.content.join(beside("template"))) {
            Some(own) => self.templates.render_text(
                &own,
                &format!("content/{}", beside("template")),
                &scopes,
            ),
            None => self.templates.render("template", &scopes),
        }
        .unwrap_or_else(|e| {
            fail(e);
            String::new()
        });
        let html = self.localise(&html, p, &mut refs);
        (html, body, refs)
    }

    fn localise(&self, html: &str, p: &Page, refs: &mut Vec<(String, String)>) -> String {
        static URL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"url\((?:"([^")]*)"|'([^')]*)'|([^)"']*))\)"#).unwrap());
        let html = self.links.rewrite(html, &p.out, |t| {
            refs.push((t.path.clone(), t.rest.clone()));
            self.links.relative(t, &p.out)
        });
        // Addresses in the stylesheet are relative to layout/.
        let Some((start, end)) = html
            .find("<style>")
            .and_then(|s| Some((s, s + html[s..].find("</style>")?)))
        else {
            return html;
        };
        let css = URL
            .replace_all(&html[start..end], |c: &Captures| {
                let file = c
                    .get(1)
                    .or(c.get(2))
                    .or(c.get(3))
                    .map_or("", |m| m.as_str());
                if external(file) || file.starts_with(['/', '#']) {
                    return c[0].to_string();
                }
                let Some(t) = self.links.resolve(&format!("/{file}"), &p.out) else {
                    return c[0].to_string();
                };
                refs.push((t.path.clone(), String::new()));
                format!("url({})", self.links.relative(&t, &p.out))
            })
            .into_owned();
        format!("{}{css}{}", &html[..start], &html[end..])
    }
}

/// The site's stylesheets as one, without comments. Placed inside each page: at this size,
/// a separate file costs more in waiting than it saves.
fn stylesheet(files: &Files, cfg: &Config, errors: &mut Vec<String>) -> String {
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
    let sheets = list(cfg.site("css"));
    if sheets.is_empty() {
        return String::new();
    }
    let mut vars = String::new();
    for (key, value) in &cfg.theme {
        let _ = write!(vars, "--{key}:{value};");
    }
    let mut css = format!(":root{{{vars}}}\n");
    for f in sheets {
        match files.get(&format!("layout/{f}")) {
            Some(text) => css.push_str(&text),
            None => errors.push(format!("site.cfg: css: layout/{f} is missing")),
        }
        css.push('\n');
    }
    COMMENT
        .replace_all(&css, "")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .fold(String::new(), |out, l| out + l + "\n")
}

pub fn build(root: &Path, drafts: bool, out: &str) -> Result<Report, Vec<String>> {
    let files = Files::new(root);
    let cfg = Config::load(&files)?;
    let content = root.join("content");
    if !content.is_dir() {
        return Err(vec!["there is no content/ folder here".into()]);
    }
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    if ["example.org", "example.com", "example.net"]
        .iter()
        .any(|h| cfg.site("url").contains(&format!("//{h}")))
    {
        warnings.push("site.cfg: url is still the placeholder; set it before publishing".into());
    }

    // ---- read
    let all_files = walk(&content);
    let keys = content::keys(&cfg);
    let sources: Vec<&String> = all_files.iter().filter(|f| f.ends_with(".md")).collect();
    let mut pages = Vec::new();
    for (page, e) in par_map(&sources, |_, src| read_page(&content, src, &cfg, &keys)) {
        errors.extend(e);
        pages.push(page);
    }
    let draft_count = pages.iter().filter(|p| p.draft).count();
    // A draft that lives in its own folder keeps everything in that folder private.
    let hidden: Vec<String> = pages
        .iter()
        .filter(|p| p.draft && !drafts && p.slug == "index" && !p.is_home())
        .map(|p| format!("{}/", dirname(&p.src)))
        .collect();
    let draft_sources: HashSet<String> = pages
        .iter()
        .filter(|p| p.draft && !drafts)
        .map(|p| p.src.clone())
        .collect();
    pages.retain(|p| !draft_sources.contains(&p.src));
    let assets: HashSet<String> = all_files
        .iter()
        .filter(|f| {
            !f.ends_with(".md")
                && !SIDECARS.contains(&extension(f).as_str())
                && !hidden.iter().any(|d| f.starts_with(d))
        })
        .cloned()
        .collect();
    let css = stylesheet(&files, &cfg, &mut errors);
    let fonts: Vec<String> = if css.is_empty() {
        vec![]
    } else {
        walk(&root.join("layout/fonts"))
            .into_iter()
            .map(|f| format!("fonts/{f}"))
            .collect()
    };

    // ---- who wrote what, tags and series
    let folder = cfg.site("author_folder");
    let authors: HashMap<String, usize> = pages
        .iter()
        .enumerate()
        .filter(|(_, p)| !folder.is_empty() && dirname(&p.src) == folder && p.slug != "index")
        .map(|(i, p)| (p.slug.clone(), i))
        .collect();
    for p in &mut pages {
        for a in &p.author_slugs {
            match authors.get(a) {
                Some(i) => p.authors.push(*i),
                None if folder.is_empty() => errors.push(format!(
                    "content/{}: \"author\" needs author_folder in site.cfg",
                    p.src
                )),
                None => {
                    let mut known: Vec<_> = authors.keys().cloned().collect();
                    known.sort();
                    errors.push(format!(
                        "content/{}: unknown author \"{a}\" (known: {})",
                        p.src,
                        known.join(", ")
                    ));
                }
            }
        }
    }
    let tags = group(&pages, |p| {
        p.tags.iter().map(|t| (slugify(t), t.clone())).collect()
    });
    let mut series = group(&pages, |p| {
        Some(p.get("series"))
            .filter(|s| !s.is_empty())
            .map(|s| (s.to_string(), s.to_string()))
            .into_iter()
            .collect()
    });
    for s in &mut series {
        s.pages.sort_by(|a, b| {
            pages[*a]
                .part
                .cmp(&pages[*b].part)
                .then_with(|| pages[*a].get("date").cmp(pages[*b].get("date")))
        });
    }
    for t in &tags {
        let src = format!("{}/{}.md", cfg.site("tags_folder"), t.id);
        if all_files.contains(&src) {
            continue;
        } // written by hand
        pages.push(Page::generated(
            src,
            cfg.fill("tagged", &t.name),
            cfg.fill("tagged_description", &t.name),
            t.pages.clone(),
            &keys,
        ));
    }

    let feeds = list(cfg.site("feeds"));
    for f in &feeds {
        if !content.join(f).is_dir() {
            errors.push(format!("site.cfg: feeds: no folder content/{f}"));
        }
    }
    let mut outputs: HashSet<String> = pages.iter().map(|p| p.out.clone()).collect();
    for f in assets.iter().chain(&fonts) {
        if !outputs.insert(f.clone()) {
            errors.push(format!(
                "content/{f}: a page is written to the same address"
            ));
        }
    }
    outputs.extend(feeds.iter().map(|f| format!("{f}/feed.xml")));

    let mut pictures: Vec<&String> = assets.iter().collect();
    pictures.sort();
    let infos: HashMap<String, Info> = par_map(&pictures, |_, f| images::inspect(&content.join(f)))
        .into_iter()
        .zip(&pictures)
        .filter_map(|(i, f)| Some(((*f).clone(), i?)))
        .collect();
    for f in &pictures {
        if let Some(i) = infos.get(*f)
            && matches!(i.kind, Kind::Gif)
            && i.bytes > cfg.media.gif_warning * 1024
        {
            warnings.push(format!(
                "content/{f}: {} KB GIF; an MP4 would be far smaller",
                i.bytes / 1024
            ));
        }
    }

    // ---- render
    let templates = Templates::load(&files, &mut errors);
    let site = Site {
        links: Links::new(cfg.site("url"), outputs),
        cfg: &cfg,
        files: &files,
        content,
        cache: root.join(".cache"),
        pages,
        templates,
        assets,
        infos,
        tags,
        series,
        css,
        feeds,
        drafts,
    };
    let rendered = par_map(&site.pages, |_, p| site.render(p));
    let mut variants = BTreeMap::new();
    for o in &rendered {
        errors.extend(o.errors.iter().cloned());
        variants.extend(o.variants.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    check_links(&site, &rendered, &variants, &mut errors);

    // ---- feeds and sitemap
    let globals = site.globals();
    let state = State::default();
    let mut written: Vec<(String, String)> = Vec::new();
    for f in &site.feeds {
        let items = site
            .folder(f)
            .into_iter()
            .filter(|i| !site.pages[*i].get("date").is_empty())
            .map(|i| {
                let p = &site.pages[i];
                let body = site.links.rewrite(&rendered[i].body, &p.out, |t| {
                    format!("{}{}", site.links.absolute(&t.path), t.rest)
                });
                Val::Obj(Rc::new(FeedItem {
                    view: View {
                        site: &site,
                        state: &state,
                        page: p,
                    },
                    body,
                }))
            })
            .collect();
        let scope = Map(vec![
            ("site_address", site.links.base.as_str().into()),
            (
                "feed_address",
                format!("{}{}/feed.xml", site.links.base, encode(f)).into(),
            ),
            ("items", Val::List(items)),
        ]);
        match site.templates.render("feeds/feed.xml", &[&globals, &scope]) {
            Ok(x) => written.push((format!("{f}/feed.xml"), x)),
            Err(e) => errors.push(e),
        }
    }
    let items = site
        .pages
        .iter()
        .filter(|p| p.out != "404.html")
        .map(|p| View::of(&site, &state, p))
        .collect();
    match site.templates.render(
        "feeds/sitemap.xml",
        &[&globals, &Map(vec![("items", Val::List(items))])],
    ) {
        Ok(x) => written.push(("sitemap.xml".into(), x)),
        Err(e) => errors.push(e),
    }
    if !errors.is_empty() {
        return Err(tidy(errors));
    }

    // ---- images, checks, output
    let background = cfg
        .theme("bg")
        .and_then(|b| standards::colours(b).first().copied())
        .unwrap_or([255, 255, 255]);
    let done = images::run(
        &site.content,
        &site.cache,
        &variants,
        &site.infos,
        &cfg.media,
        background,
    )?;
    // An original is published only if something other than its converted versions points to it.
    let direct: HashSet<&str> = rendered
        .iter()
        .flat_map(|o| o.refs.iter().map(|(t, _)| t.as_str()))
        .collect();
    let converted: HashSet<&str> = variants.values().map(|v| v.src.as_str()).collect();
    let mut copies: Vec<(String, PathBuf)> = site
        .assets
        .iter()
        .filter(|f| !converted.contains(f.as_str()) || direct.contains(f.as_str()))
        .map(|f| (f.clone(), site.content.join(f)))
        .collect();
    copies.extend(
        fonts
            .iter()
            .map(|f| (f.clone(), root.join("layout").join(f))),
    );
    copies.extend(done);

    if cfg.standards != Standards::Off {
        let sizes: HashMap<&str, u64> = par_map(&copies, |_, (f, from)| {
            (f.clone(), std::fs::metadata(from).map_or(0, |m| m.len()))
        })
        .into_iter()
        .zip(&copies)
        .map(|((_, n), (f, _))| (f.as_str(), n))
        .collect();
        let mut found = standards::theme(&cfg);
        found.extend(
            par_map(&site.pages, |i, p| {
                standards::page(
                    &rendered[i].html,
                    &p.out,
                    &site.links,
                    &sizes,
                    cfg.page_budget,
                )
                .into_iter()
                .map(|m| {
                    format!(
                        "{}: {m}",
                        if p.listed.is_some() {
                            p.out.clone()
                        } else {
                            format!("content/{}", p.src)
                        }
                    )
                })
                .collect::<Vec<_>>()
            })
            .into_iter()
            .flatten(),
        );
        if cfg.standards == Standards::Enforce && !site.drafts && !found.is_empty() {
            return Err(tidy(found));
        }
        warnings.extend(tidy(found));
    }
    for (p, o) in site.pages.iter().zip(rendered) {
        written.push((p.out.clone(), o.html));
    }
    publish(root, out, &copies, &written).map_err(|e| vec![format!("cannot write {out}/: {e}")])?;
    Ok(Report {
        pages: site.pages.len(),
        files: copies.len(),
        drafts: draft_count,
        warnings,
    })
}

fn tidy(mut messages: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    messages.retain(|m| seen.insert(m.clone()));
    messages
}

struct FeedItem<'a> {
    view: View<'a>,
    body: String,
}
impl Scope for FeedItem<'_> {
    fn get(&self, key: &str) -> Option<Val<'_>> {
        if key == "feed_body" {
            Some(self.body.as_str().into())
        } else {
            self.view.get(key)
        }
    }
}

fn check_links(
    site: &Site,
    rendered: &[Output],
    variants: &BTreeMap<String, Variant>,
    errors: &mut Vec<String>,
) {
    static ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"\s(?:id|name)="([^"]*)""#).unwrap());
    let index: HashMap<&str, usize> = site
        .pages
        .iter()
        .enumerate()
        .map(|(i, p)| (p.out.as_str(), i))
        .collect();
    let mut ids: HashMap<usize, HashSet<String>> = HashMap::new();
    for (p, o) in site.pages.iter().zip(rendered) {
        for (target, rest) in &o.refs {
            if !site.links.outputs.contains(target) && !variants.contains_key(target) {
                errors.push(format!(
                    "content/{}: broken link: {target} is not in the {}site",
                    p.src,
                    if site.drafts { "" } else { "published " }
                ));
                continue;
            }
            let Some((_, hash)) = rest.split_once('#').filter(|(_, h)| !h.is_empty()) else {
                continue;
            };
            let Some(i) = index.get(target.as_str()) else {
                continue;
            };
            let known = ids.entry(*i).or_insert_with(|| {
                ID.captures_iter(&rendered[*i].html)
                    .map(|c| unesc(&c[1]))
                    .collect()
            });
            if !known.contains(&decode(hash)) {
                errors.push(format!(
                    "content/{}: broken link: no heading #{hash} in {target}",
                    p.src
                ));
            }
        }
    }
}

/// Written to the side, then swapped in, so a failed build never damages the live one.
fn publish(
    root: &Path,
    out: &str,
    copies: &[(String, PathBuf)],
    written: &[(String, String)],
) -> std::io::Result<()> {
    let (tmp, old, dest) = (
        root.join(format!(".build-{}", std::process::id())),
        root.join(format!(".build-old-{}", std::process::id())),
        root.join(out),
    );
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(&tmp)?;
        let folders: HashSet<&str> = copies
            .iter()
            .map(|(f, _)| dirname(f))
            .chain(written.iter().map(|(f, _)| dirname(f)))
            .collect();
        for d in folders {
            std::fs::create_dir_all(tmp.join(d))?;
        }
        for r in par_map(copies, |_, (f, from)| std::fs::copy(from, tmp.join(f))) {
            r?;
        }
        for r in par_map(written, |_, (f, text)| std::fs::write(tmp.join(f), text)) {
            r?;
        }
        if dest.exists() {
            std::fs::rename(&dest, &old)?;
        }
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            let _ = std::fs::rename(&old, &dest);
            return Err(e);
        }
        Ok(())
    };
    let result = write();
    let _ = std::fs::remove_dir_all(&tmp);
    if dest.exists() {
        let _ = std::fs::remove_dir_all(&old);
    }
    result
}
