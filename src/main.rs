mod build;
mod config;
mod content;
mod files;
mod images;
mod links;
mod markdown;
mod serve;
mod standards;
mod template;
mod util;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use template::Map;

const USAGE: &str = "unclank init my-site                  start a new site in a new folder
unclank new posts \"Title\" [author]    start a draft in any folder of content/
unclank serve [port]                  preview with drafts, reloads on save
unclank build                         write the public site to public/
unclank copy [layout/style.css]       copy a built-in file into the site to change it; alone, lists them
unclank clean                         delete public/, .preview/ and .cache/";

/// The site this is run in: the nearest folder up with a site.cfg.
fn root() -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    here.ancestors()
        .find(|d| d.join("site.cfg").is_file())
        .map(Path::to_path_buf)
        .ok_or("there is no site.cfg here; start a site with: unclank init my-site".into())
}

fn write_new(path: &Path, text: &str) -> Result<(), String> {
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    let run = || {
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        std::fs::write(path, text)
    };
    run().map_err(|e: std::io::Error| format!("{}: {e}", path.display()))
}

/// Today in the reader's own time zone, or in UTC on systems without a `date` command.
fn today() -> String {
    let local = std::process::Command::new("date")
        .arg("+%Y-%m-%d")
        .output()
        .ok();
    let local = local.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    local
        .filter(|d| util::day_number(d).is_some())
        .unwrap_or_else(|| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            util::date_of(now.map_or(0, |t| (t.as_secs() / 86400).cast_signed()))
        })
}

fn run(args: &[&str]) -> Result<(), String> {
    match args {
        ["build"] => {
            let start = std::time::Instant::now();
            let r = build::build(&root()?, false, "public")
                .map_err(|e| format!("{}\n\nNot built; public/ is unchanged.", e.join("\n")))?;
            for w in &r.warnings {
                eprintln!("warning: {w}");
            }
            let drafts = if r.drafts > 0 {
                format!(", {} draft(s) left out", r.drafts)
            } else {
                String::new()
            };
            println!(
                "public/: {} pages, {} files{drafts}, in {} ms",
                r.pages,
                r.files,
                start.elapsed().as_millis()
            );
        }
        ["serve", rest @ ..] if rest.len() < 2 => {
            let root = root()?;
            let port = match rest {
                [p] => p.parse().map_err(|_| format!("\"{p}\" is not a port"))?,
                _ => {
                    config::Config::load(&files::Files::new(&root))
                        .map_err(|e| e.join("\n"))?
                        .port
                }
            };
            serve::serve(&root, port)?;
        }
        ["init", dir] => {
            let dir = Path::new(dir);
            if dir.read_dir().is_ok_and(|mut d| d.next().is_some()) {
                return Err(format!("{} is not empty", dir.display()));
            }
            for (name, text) in files::STARTER {
                write_new(
                    &dir.join(if *name == "gitignore" {
                        ".gitignore"
                    } else {
                        name
                    }),
                    text,
                )?;
            }
            println!(
                "{0} is ready. Next:\n  cd {0}\n  unclank serve",
                dir.display()
            );
        }
        ["new", section, title, rest @ ..] if rest.len() < 2 => {
            let root = root()?;
            let author = rest.first().copied().unwrap_or("");
            let files = files::Files::new(&root);
            let cfg = config::Config::load(&files).map_err(|e| e.join("\n"))?;
            let section = section.trim_matches('/');
            if !root.join("content").join(section).is_dir() {
                return Err(format!("no folder content/{section}"));
            }
            if !author.is_empty() {
                let page = format!("content/{}/{author}.md", cfg.site("author_folder"));
                if cfg.site("author_folder").is_empty() || !root.join(&page).is_file() {
                    return Err(format!("no author {page}"));
                }
            }
            let mut errors = vec![];
            let templates = template::Templates::load(&files, &mut errors);
            let text = templates
                .render(
                    "new.md",
                    &[&Map(vec![
                        ("title", (*title).into()),
                        ("date", today().into()),
                        ("author", author.into()),
                    ])],
                )
                .map_err(|e| {
                    errors.push(e);
                    errors.join("\n")
                })?;
            let path = format!("content/{section}/{}/index.md", util::slugify(title));
            write_new(&root.join(&path), &text)?;
            println!("{path}");
        }
        ["copy"] => {
            for (name, _) in files::DEFAULTS {
                println!("{name}");
            }
        }
        ["copy", name] => {
            let text = files::built_in(name)
                .ok_or_else(|| format!("no built-in file {name}; see them with: unclank copy"))?;
            if *name == "site.cfg" {
                print!("{text}");
                return Ok(());
            }
            write_new(&root()?.join(name), text)?;
            println!("{name}");
        }
        ["clean"] => {
            let root = root()?;
            for d in ["public", ".preview", ".cache"] {
                if root.join(d).exists() {
                    std::fs::remove_dir_all(root.join(d)).map_err(|e| format!("{d}: {e}"))?;
                }
            }
        }
        ["version" | "--version"] => println!("unclank {}", env!("CARGO_PKG_VERSION")),
        [] | ["help" | "--help" | "-h"] => println!("{USAGE}"),
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
