//! The files built into the program. A site's own file of the same name replaces one of these.
use crate::util::read;
use std::path::{Path, PathBuf};

macro_rules! embed {
    ($dir:literal: $($name:literal),* $(,)?) => { &[$(($name, include_str!(concat!("../", $dir, "/", $name)))),*] };
}

pub const DEFAULTS: &[(&str, &str)] = embed!("defaults":
    "site.cfg", "config/code.cfg", "config/media.cfg", "config/socials.cfg", "config/text.cfg", "config/theme.cfg",
    "layout/template.html", "layout/style.css", "layout/new.md",
    "layout/blocks/cards.html", "layout/blocks/index.html", "layout/blocks/list.html", "layout/blocks/people.html",
    "layout/blocks/series.html", "layout/blocks/tags.html",
    "layout/feeds/feed.xml", "layout/feeds/sitemap.xml",
    "layout/media/audio.html", "layout/media/embed.html", "layout/media/figure.html", "layout/media/loop.html",
    "layout/media/row.html", "layout/media/snippet.html", "layout/media/video.html",
    "layout/pages/article.html", "layout/pages/author.html", "layout/pages/home.html", "layout/pages/page.html", "layout/pages/tag.html",
    "layout/parts/body.html", "layout/parts/byline.html", "layout/parts/credits.html", "layout/parts/role-and-links.html", "layout/parts/series.html",
);

pub const STARTER: &[(&str, &str)] = embed!("starter":
    "site.cfg", "gitignore", "layout/nav.md", "layout/footer.md",
    "content/index.md", "content/404.md", "content/posts/index.md", "content/posts/hello/index.md",
);

pub fn built_in(name: &str) -> Option<&'static str> {
    DEFAULTS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, text)| *text)
}

pub struct Files {
    pub root: PathBuf,
}

impl Files {
    pub fn new(root: &Path) -> Self {
        Files { root: root.into() }
    }
    /// The site's own version of a file.
    pub fn own(&self, name: &str) -> Option<String> {
        read(&self.root.join(name))
    }
    /// The site's own version, or else the built-in one.
    pub fn get(&self, name: &str) -> Option<String> {
        self.own(name).or_else(|| built_in(name).map(String::from))
    }
}
