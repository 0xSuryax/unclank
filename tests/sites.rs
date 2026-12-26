//! Builds small sites with the real program and looks at what comes out.
use image::{Rgb, RgbImage, Rgba, RgbaImage};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Site(PathBuf);
impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const CFG: &str = "title: T\nurl: https://t.test/sub/\ndescription: About.\nfeeds: posts\nauthor_folder: people\n";

impl Site {
    fn empty() -> Site {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "unclank-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Site(dir)
    }
    fn new(files: &[(&str, &str)]) -> Site {
        let s = Site::empty();
        for (f, t) in [
            ("site.cfg", CFG),
            ("layout/nav.md", "[Home](/index.md)"),
            (
                "content/index.md",
                "---\ntitle: Home\n---\n{{list posts}}\n",
            ),
            ("content/people/ann.md", "---\ntitle: Ann\n---\n"),
            (
                "content/posts/index.md",
                "---\ntitle: Posts\n---\n{{list posts}}\n",
            ),
        ] {
            s.write(f, t);
        }
        for (f, t) in files {
            s.write(f, t);
        }
        s
    }
    fn write(&self, f: &str, data: impl AsRef<[u8]>) {
        let p = self.0.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    fn run(&self, args: &[&str]) -> (bool, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_unclank"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    }
    fn build(&self) -> String {
        let (ok, out) = self.run(&["build"]);
        assert!(ok, "{out}");
        out
    }
    #[track_caller]
    fn fails(&self, message: &str) {
        let (ok, out) = self.run(&["build"]);
        assert!(
            !ok && out.contains(message),
            "wanted: {message}\ngot: {out}"
        );
    }
    fn read(&self, f: &str) -> String {
        String::from_utf8_lossy(
            &std::fs::read(self.0.join("public").join(f)).unwrap_or_else(|_| panic!("no {f}")),
        )
        .into_owned()
    }
    fn has(&self, f: &str) -> bool {
        self.0.join("public").join(f).exists()
    }
}

#[track_caller]
fn has(text: &str, wanted: &[&str]) {
    for w in wanted {
        assert!(text.contains(w), "missing: {w}\nin: {text}");
    }
}
fn post(extra: &str, body: &str) -> String {
    format!("---\ntitle: A & B\ndate: 2026-01-02\n{extra}---\n{body}")
}

#[test]
fn a_new_site_builds_without_mistakes() {
    let s = Site::empty();
    assert!(s.run(&["init", "x"]).0);
    let s = Site(s.0.join("x"));
    let out = s.build();
    assert_eq!(out.matches("warning").count(), 1, "{out}"); // only the placeholder address
    assert!(s.run(&["new", "posts", "My \"C++\" post"]).0);
    assert!(
        s.0.join("content/posts/my-cpp-post/index.md").exists()
            && !s.run(&["new", "posts", "My C++ post"]).0
    );
    assert!(s.run(&["copy", "layout/style.css"]).0 && !s.run(&["copy", "layout/style.css"]).0);
    let _ = std::fs::remove_dir_all(s.0.parent().unwrap());
}

#[test]
fn drafts_stay_out_of_the_public_site() {
    let s = Site::new(&[
        (
            "content/posts/x/index.md",
            &post("draft: true\ntags: hush\n", "secret"),
        ),
        ("content/posts/x/poc.bin", "x"),
    ]);
    s.build();
    assert!(!s.has("posts/x") && !s.has("tags"));
    for f in ["index.html", "posts/feed.xml", "sitemap.xml"] {
        assert!(!s.read(f).contains("posts/x"), "{f}");
    }
}

#[test]
fn links_are_relative_in_pages_and_absolute_in_the_feed() {
    let s = Site::new(&[
        (
            "content/posts/x/index.md",
            &post(
                "",
                "## Part\n[h](/index.md) [n](../../people/ann.md) [a](/posts/x/index.md#part) <a href=\"f.zip\">f</a> [p](/posts)",
            ),
        ),
        ("content/posts/x/f.zip", ""),
        (
            "content/404.md",
            "---\ntitle: Gone\n---\n[h](/posts/x/index.md)",
        ),
    ]);
    s.build();
    has(
        &s.read("posts/x/index.html"),
        &[
            "href=\"../../\"",
            "href=\"../../people/ann.html\"",
            "href=\"./#part\"",
            "href=\"f.zip\"",
            "href=\"../\"",
        ],
    );
    has(
        &s.read("index.html"),
        &["href=\"posts/x/\"", "href=\"./\" aria-current=\"page\""],
    );
    has(&s.read("404.html"), &["href=\"/sub/posts/x/\""]);
    has(
        &s.read("posts/feed.xml"),
        &[
            "https://t.test/sub/posts/x/f.zip",
            "<pubDate>Fri, 02 Jan 2026 00:00:00 GMT",
        ],
    );
}

#[test]
fn mistakes_stop_the_build_and_leave_the_old_site_alone() {
    let s = Site::new(&[]);
    s.build();
    for (message, extra, body) in [
        ("broken link: posts/gone.html", "", "[x](gone.md)"),
        ("no heading #nope", "", "[x](#nope)"),
        ("broken link: posts/no.png", "", "![x](no.png)"),
        (
            "x.md:6: unknown snippet language \"klingon\"",
            "",
            "\n```klingon\nx\n```",
        ),
        ("outside content/", "", "```c file=../../site.cfg\n```"),
        ("unknown block", "", "{{nope}}"),
        ("needs a folder", "", "{{list}}"),
        ("x.md:4: unknown key \"tag\"", "tag: x\n", ""),
        ("unknown author \"bob\"", "author: bob\n", ""),
        ("real date", "updated: 2026-02-30\n", ""),
    ] {
        s.write("content/posts/x.md", post(extra, body));
        s.fails(message);
        assert!(s.has("index.html") && !s.has("posts/x.html"));
    }
    assert!(!std::fs::read_dir(&s.0).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".build")
    }));
}

#[test]
fn mistakes_in_settings_and_layout_name_the_file() {
    for (file, text, message) in [
        (
            "layout/blocks/list.html",
            "{{#items}}{{titel}}{{/items}}",
            "layout/blocks/list: there is no {{titel}} here",
        ),
        (
            "layout/blocks/list.html",
            "{{#items}}",
            "layout/blocks/list.html: {{#items}} is never closed",
        ),
        (
            "config/socials.cfg",
            "x: broken",
            "config/socials.cfg: x: expected",
        ),
        (
            "config/media.cfg",
            "slot.card.sizes: {nope}",
            "{nope} is not in config/theme.cfg",
        ),
        (
            "site.cfg",
            "title: T\nurl: https://t.test/\ntoc_min: few",
            "\"toc_min\" must be a number",
        ),
        (
            "site.cfg",
            "title: T\nurl: https://t.test/\ncss: gone.css",
            "layout/gone.css is missing",
        ),
        (
            "site.cfg",
            "title: T\nurl: https://t.test/\ncolour: x",
            "unknown setting \"colour\"",
        ),
    ] {
        Site::new(&[("content/posts/x.md", &post("", "Hi.")), (file, text)]).fails(message);
    }
}

#[test]
fn media_and_snippets() {
    let s = Site::new(&[
        (
            "content/posts/x.md",
            &post(
                "",
                "note[^1]\n\n[^1]: foot\n\n![v](v.mp4 \"cap `x`\")\n\n![l](v.mp4#loop)\n\n![y](https://youtu.be/abcdefghijk)\n\n![y](https://www.youtube.com/watch?t=3&v=abcdefghijk)\n\n```c title=\"a.c\" mark=2\n/* one\ntwo */\n```\n\n```text file=s.c lines=2-3\n```\n\n`{{list posts}}`\n\n    <a href=\"gone.md\">\n",
            ),
        ),
        ("content/posts/v.mp4", ""),
        ("content/posts/s.c", "one\ntwo\nthree\nfour\n"),
    ]);
    for _ in 0..2 {
        // the second time from the cache
        s.build();
        let html = s.read("posts/x.html");
        has(
            &html,
            &[
                "<figure><video src=\"v.mp4\"",
                "<figcaption>cap <code>x</code></figcaption></figure>",
                "autoplay loop muted",
                "youtube-nocookie.com/embed/abcdefghijk",
                "<mark><span class=\"c\">two */</span></mark>",
                "two\nthree</code>",
                "<code>{{list posts}}</code>",
            ],
        );
        assert_eq!(html.matches("youtube-nocookie").count(), 2);
        assert!(!html.contains("<script"));
    }
}

#[test]
fn notes_and_warnings_become_boxes() {
    let s = Site::new(&[
        ("config/text.cfg", "box.note: Hinweis\nbox.info: Info"),
        (
            "content/a.md",
            "---\ntitle: A\n---\n> [!NOTE]\n> Some *text*.\n\n> [!warning] Mind <this>\n>\n> - Hot\n\n> [!INFO]\n> ```c\n> int x;\n> ```\n\n> [!CHALLENGE]\n> Try it.\n\n> Just a quote.\n",
        ),
    ]);
    s.build();
    has(
        &s.read("a.html"),
        &[
            "<div class=\"box box-note\">\n<p class=\"box-title\">Hinweis</p>\n<p>Some <em>text</em>.</p>\n</div>",
            "<div class=\"box box-warning\">\n<p class=\"box-title\">Mind &lt;this&gt;</p>\n<ul>",
            "<div class=\"box box-info\">\n<p class=\"box-title\">Info</p>\n<pre",
            ">Challenge</p>",
            "<blockquote>\n<p>Just a quote.",
        ],
    );
    s.write("content/a.md", "---\ntitle: A\n---\n> [!NOTTE]\n> Text.\n");
    s.fails("content/a.md:4: unknown box [!NOTTE]");
}

#[test]
fn snippets_fold_and_have_numbers() {
    let s = Site::new(&[
        (
            "content/a.md",
            "---\ntitle: A\n---\n```text file=s.txt lines=2-3 mark=1 numbers fold\n```\n",
        ),
        ("content/s.txt", "one\ntwo\nthree\nfour\n"),
    ]);
    s.build();
    has(
        &s.read("a.html"),
        &[
            "<details class=\"fold\"><summary><code>s.txt</code></summary><pre",
            "<span data-n=\"2\"></span><mark>two</mark>\n<span data-n=\"3\"></span>three</code></pre></details>",
        ],
    );
    s.write(
        "content/a.md",
        "---\ntitle: A\n---\n```c fold\nint x;\n```\n",
    );
    s.fails("fold needs a title");
}

#[test]
fn images_in_one_paragraph_share_a_figure() {
    let png = bytes(noisy(1200, 600), image::ImageFormat::Png);
    let s = Site::new(&[(
        "content/a.md",
        "---\ntitle: A\n---\n![left](a.png)\n![right](b.png \"Both\")\n\nText ![in](a.png) line.\n",
    )]);
    for f in ["a.png", "b.png"] {
        std::fs::write(s.0.join("content").join(f), &png).unwrap();
    }
    s.build();
    let html = s.read("a.html");
    has(
        &html,
        &[
            "<figure><div class=\"row\"><a href=\"a.png.full.webp\"><img src=\"a.png.row-960w.webp\"",
            "alt=\"right\"",
            "</div><figcaption>Both</figcaption></figure>",
            "Text <",
        ],
    );
    assert_eq!(html.matches("<figure>").count(), 1);
}

#[test]
fn social_handles_become_links() {
    let s = Site::new(&[(
        "content/people/ann.md",
        "---\ntitle: Ann\ntwitter: @a_b\nlinkedin: https://www.linkedin.com/in/c-d/\ngithub:\n---\n",
    )]);
    s.build();
    has(
        &s.read("people/ann.html"),
        &[
            "href=\"https://x.com/a_b\"",
            "href=\"https://www.linkedin.com/in/c-d/\"",
        ],
    );
    assert!(!s.read("people/ann.html").contains("GitHub"));
    s.write(
        "content/people/ann.md",
        "---\ntitle: Ann\ngithub: my name\n---\n",
    );
    s.fails("github: expected a handle");
}

#[test]
fn stylesheets_are_inlined_with_working_addresses_and_can_be_left_out() {
    let s = Site::new(&[
        (
            "layout/style.css",
            "/* note */ @font-face { src: url(fonts/a.woff2); font-display: swap }",
        ),
        ("layout/fonts/a.woff2", "x"),
        ("content/404.md", "---\ntitle: Gone\n---\n"),
        ("content/posts/x/index.md", &post("", "First *words* here.")),
    ]);
    s.build();
    assert!(
        s.read("index.html").contains("url(fonts/a.woff2)")
            && !s.read("index.html").contains("note")
    );
    has(
        &s.read("posts/x/index.html"),
        &[
            "url(../../fonts/a.woff2)",
            "name=\"description\" content=\"First words here.\"",
        ],
    );
    has(&s.read("404.html"), &["url(/sub/fonts/a.woff2)"]);
    s.write("site.cfg", format!("{CFG}css:\n"));
    s.build();
    assert!(!s.read("index.html").contains("<style") && !s.has("fonts"));
}

#[test]
fn series_and_order() {
    let named = |t: &str, extra: &str| post(extra, "").replace("A & B", t);
    let s = Site::new(&[
        ("content/posts/b.md", &named("Two", "series: S\npart: 2\n")),
        ("content/posts/a.md", &named("One", "series: S\npart: 1\n")),
        ("content/series.md", "---\ntitle: Series\n---\n{{series}}\n"),
        ("content/docs/a.md", "---\ntitle: Last\n---\n"),
        ("content/docs/b.md", "---\ntitle: Mid\norder: 2\n---\n"),
        ("content/docs/c.md", "---\ntitle: First\norder: 1\n---\n"),
        (
            "content/docs.md",
            "---\ntitle: Docs\n---\n{{index docs}}\n\n{{index docs 1}}\n",
        ),
    ]);
    s.build();
    let at = |h: &str, t: &str| {
        h.find(&format!(">{t}</a>"))
            .unwrap_or_else(|| panic!("no {t} in {h}"))
    };
    let h = s.read("series.html");
    assert!(at(&h, "One") < at(&h, "Two"));
    has(
        &s.read("posts/a.html"),
        &["<strong>One</strong>", "href=\"b.html\""],
    );
    let h = s.read("docs.html");
    assert!(at(&h, "First") < at(&h, "Mid") && at(&h, "Mid") < at(&h, "Last"));
    assert_eq!(
        (h.matches(">First<").count(), h.matches(">Mid<").count()),
        (2, 1)
    );
}

fn noisy(w: u32, h: u32) -> RgbImage {
    let mut n = 1u32;
    RgbImage::from_fn(w, h, |_, _| {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let v = 118 + (n >> 28) as u8;
        Rgb([v, v, v])
    })
}
fn bytes(img: impl Into<image::DynamicImage>, format: image::ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    img.into().write_to(&mut out, format).unwrap();
    out.into_inner()
}

#[test]
fn images_are_webp_sized_to_where_they_appear() {
    let s = Site::new(&[
        (
            "content/posts/x/index.md",
            &post(
                "image: photo.jpg\n",
                "![big](photo.jpg \"cap\")\n\n![small](small.png)\n\n![turned](turned.jpg)\n\n![d](d.svg)\n\n![g](g.gif)\n",
            ),
        ),
        (
            "content/posts/x/d.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 40 30\"/>",
        ),
        ("site.cfg", &format!("{CFG}page_budget: 5000\n")),
    ]);
    s.write(
        "content/posts/x/photo.jpg",
        bytes(noisy(2000, 1000), image::ImageFormat::Jpeg),
    );
    s.write(
        "content/posts/x/small.png",
        bytes(noisy(300, 200), image::ImageFormat::Png),
    );
    // A camera's note: SECRET, and "turn me a quarter".
    let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x02\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\x82\x98\0\x02\0\0\0\x07\0\0\0\x26\0\0\0\0SECRET\0".to_vec();
    let mut turned = bytes(noisy(300, 200), image::ImageFormat::Jpeg);
    let mut segment = vec![0xff, 0xe1, 0, (exif.len() + 2) as u8];
    segment.append(&mut exif);
    turned.splice(2..2, segment);
    s.write("content/posts/x/turned.jpg", turned);
    let mut gif = vec![];
    {
        let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
        for c in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            e.encode_frame(image::Frame::from_parts(
                RgbaImage::from_pixel(20, 10, Rgba(c)),
                0,
                0,
                image::Delay::from_numer_denom_ms(200, 1),
            ))
            .unwrap();
        }
    }
    s.write("content/posts/x/g.gif", gif);
    s.build();
    let html = s.read("posts/x/index.html");
    has(
        &html,
        &[
            "<a href=\"photo.jpg.full.webp\"><img src=\"photo.jpg.1472w.webp\" srcset=\"photo.jpg.480w.webp 480w, ",
            " 1472w\" sizes=\"(min-width: 768px) 736px, calc(100vw - 2rem)\" width=\"2000\" height=\"1000\" alt=\"big\"></a>",
            "srcset=\"small.png.300w.webp 300w\"",
            "loading=\"lazy\"",
            "width=\"200\" height=\"300\" alt=\"turned\"",
            "<img src=\"d.svg\" width=\"40\" height=\"30\"",
            "<img class=\"gif\" src=\"g.gif.webp\" width=\"20\" height=\"10\"",
            "og:image\" content=\"https://t.test/sub/posts/x/photo.jpg.preview.jpg\"",
        ],
    );
    assert!(!s.has("posts/x/photo.jpg") && !s.has("posts/x/small.png"));
    has(
        &s.read("posts/feed.xml"),
        &["srcset=&quot;https://t.test/sub/posts/x/photo.jpg.480w.webp 480w"],
    );
    assert!(!s.read("posts/x/turned.jpg.200w.webp").contains("SECRET"));
    let size = |f: &str| image::image_dimensions(s.0.join("public/posts/x").join(f)).unwrap();
    assert_eq!(
        (
            size("photo.jpg.480w.webp"),
            size("turned.jpg.200w.webp"),
            size("photo.jpg.preview.jpg")
        ),
        ((480, 240), (200, 300), (1200, 600))
    );
    has(&s.read("posts/x/g.gif.webp"), &["ANIM", "ANMF"]);
}

#[test]
fn everything_can_be_changed_from_the_site() {
    let s = Site::new(&[
        (
            "content/posts/x.md",
            &post("layout: note\nstatus: solved\nauthor: ann\n", "Hi."),
        ),
        ("content/names.md", "---\ntitle: P\n---\n{{names posts}}\n"),
        ("content/recipes/index.md", "---\ntitle: R\n---\n"),
        ("content/recipes/soup.md", "---\ntitle: Soup\n---\n"),
        ("layout/pages/recipe.html", "<h1>Cook {{title}}</h1>"),
        (
            "layout/blocks/names.html",
            "<ul>{{#items}}<li>{{title}} {{status}}</li>{{/items}}</ul>",
        ),
        (
            "layout/pages/note.html",
            "<h1>{{title}}</h1><p class=\"note\">{{status}}</p>{{{body}}}",
        ),
        (
            "content/people/ann.md",
            "---\ntitle: Ann\nmastodon: abc\n---\n",
        ),
        (
            "site.cfg",
            &format!("{CFG}fields: status\nlayout.recipes: recipe\n"),
        ),
        (
            "config/socials.cfg",
            "mastodon: Mastodon https://m.test/@{handle}\n",
        ),
        ("config/theme.cfg", "accent: #004400\n"),
        ("config/text.cfg", "work: Output\n"),
    ]);
    s.build();
    has(&s.read("names.html"), &["<li>A &amp; B solved</li>"]);
    has(&s.read("posts/x.html"), &["<p class=\"note\">solved</p>"]);
    has(&s.read("recipes/soup.html"), &["<h1>Cook Soup</h1>"]);
    assert!(!s.read("recipes/index.html").contains("Cook"));
    has(
        &s.read("people/ann.html"),
        &["href=\"https://m.test/@abc\"", "<h2>Output</h2>"],
    );
    has(&s.read("index.html"), &["--accent:#004400;"]);
}

#[test]
fn standards_are_enforced() {
    let s = Site::new(&[
        (
            "content/posts/x.md",
            &post(
                "",
                "## A\n\n#### B\n\n[here](/index.md)\n\n<img src=\"/a.bin\">\n\n<iframe src=\"https://a.test/\"></iframe>",
            ),
        ),
        ("content/a.bin", "x"),
        ("config/theme.cfg", "muted: #777777\n"),
    ]);
    for m in [
        "level 4 heading follows a level 2",
        "\"here\" does not say",
        "image without alt text: ../a.bin",
        "without width and height",
        "embedded page without a title",
        "\"muted\" on \"bg\"",
    ] {
        s.fails(m);
    }
    s.write("site.cfg", format!("{CFG}standards: warn\n"));
    has(&s.build(), &["warning: content/posts/x.md: a level 4"]);
    s.write("site.cfg", format!("{CFG}standards: off\n"));
    assert!(!s.build().contains("warning"));
    let s = Site::new(&[("content/index.css", &"a".repeat(600_000))]);
    s.fails("the limit is 500 KB");
}

#[test]
fn the_preview_serves_drafts_ranges_and_nothing_else() {
    let s = Site::new(&[
        ("content/posts/x/index.md", &post("draft: true\n", "secret")),
        ("content/v.mp4", "0123456789"),
    ]);
    let port = 20000 + (std::process::id() % 20000) as u16;
    let mut server = Command::new(env!("CARGO_BIN_EXE_unclank"))
        .args(["serve", &port.to_string()])
        .current_dir(&s.0)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let get = |path: &str, extra: &str, host: &str| -> String {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(c, "GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra}\r\n").unwrap();
        let mut out = vec![];
        c.read_to_end(&mut out).unwrap();
        String::from_utf8_lossy(&out).into_owned()
    };
    for _ in 0..200 {
        if s.0.join(".preview/index.html").exists()
            && std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let host = format!("localhost:{port}");
    let page = std::panic::catch_unwind(|| {
        has(
            &get("/posts/x/", "", &host),
            &["200 OK", "secret", "__reload"],
        );
        has(
            &get("/posts/x", "", &host),
            &["302 Found", "Location: /posts/x/"],
        );
        has(
            &get("/v.mp4", "Range: bytes=2-4\r\n", &host),
            &["206 Partial", "bytes 2-4/10", "\r\n\r\n234"],
        );
        for bad in ["/../site.cfg", "/%2e%2e/site.cfg", "//etc/hosts"] {
            assert!(!get(bad, "", &host).contains("200 OK"), "{bad}");
        }
        has(&get("/", "", "evil.test"), &["403"]);
    });
    let _ = server.kill();
    let _ = server.wait();
    page.unwrap();
}
