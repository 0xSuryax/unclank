# unclank

Turns a folder of Markdown into a fast, plain HTML website. For blogs, portfolios, documentation
and project pages. **[Read the documentation](https://unclank.mintlify.site)**

- **One program.** About 5 MB, with nothing else to install: no Node, Python or Pandoc.
- **No CMS.** The site is a folder of text files. There is no database and no admin page.
- **Plain output.** No JavaScript, and works with no stylesheet at all.
- **Fast.** Pages build in milliseconds, and are checked against speed and accessibility rules every time.
- **Nothing is fixed.** Every colour, word and piece of HTML can be replaced by the site.

## Install

Download the program for Linux, macOS or Windows from the
[releases page](https://github.com/0xSuryax/unclank/releases/latest), and put it in a folder on your
`PATH`. The [installation page](https://unclank.mintlify.site/installation) has the commands.

Or compile it, with [Rust](https://rustup.rs) 1.89 or newer and a C compiler:

    cargo install --git https://github.com/0xSuryax/unclank

## Start a site

    unclank init my-site
    cd my-site
    unclank serve                     preview at http://localhost:8000, reloads on save
    unclank new posts "My title"      start a draft
    unclank build                     write the public site to public/

Upload `public/` to any static web host. `content/favicon.svg` (or `.png`, `.ico`) becomes the site's icon.

## What is in a site

    site.cfg     title, address and other settings
    content/     every .md file becomes a page; everything else is copied beside it
    layout/      nav.md, footer.md, and any HTML or CSS you replace
    config/      only the settings you change

A site holds only what differs from the built-in files. To change one, copy it in first:

    unclank copy                      list the built-in files
    unclank copy layout/style.css     put one in your site, ready to edit
    unclank copy site.cfg             show every setting, with explanations

In `config/` and `site.cfg` you can keep just the lines you change; the rest stay built in.

## Changing things

| To | Do this |
|----|---------|
| Change a colour, font or width | set it in `config/theme.cfg` |
| Change wording, or translate the site | set it in `config/text.cfg` |
| Change the menu or footer | edit `layout/nav.md` or `layout/footer.md` |
| Add a social network | `mastodon: Mastodon https://mastodon.social/@{handle}` in `config/socials.cfg` |
| Add a video site | add an `embed.` line to `config/media.cfg` |
| Change how a list or card looks | copy its file from `layout/blocks/` and edit it |
| Add a new kind of list | add `layout/blocks/name.html`, then write `{{name posts}}` in a page |
| Give a page its own design | add `layout/pages/name.html`, then put `layout: name` in the page |
| Give a whole folder its own design | `layout.recipes: name` in `site.cfg` |
| Add your own setting to pages | list it under `fields:` in `site.cfg`, then use `{{it}}` in `layout/` |
| Use no stylesheet | `css:` in `site.cfg`, left empty |

In `layout/`, `{{title}}` prints a value and `{{{body}}}` prints HTML as is. `{{#items}}...{{/items}}`
repeats for each item, or shows its contents only if the value is set. `{{^items}}...{{/items}}` is
the opposite. `{{>parts/name}}` includes another file. A name that does not exist is an error.

## Writing

    ---
    title: Required
    date: 2026-01-31          makes it a post, with a place in the feed
    description: Shown in lists, search results and link previews
    tags: linux, kernel
    draft: true               delete this line to publish
    ---

Also: `updated`, `image` (cards and link previews), `series` and `part`, `order` (its place in lists,
before newest first), `toc: true` or `false`, `layout`, and `links: Name https://address`.

Start headings at `##`; the title is already the `#`. Link to pages by their `.md` file:
`[text](../other/index.md)` or `[text](/about.md)`.

- **Images, video, audio:** `![description](file.png "Optional caption")`. Drop in full-size files:
  images become WebP in several sizes, without metadata such as GPS position. `clip.mp4#loop` plays
  silently on repeat. A YouTube or Vimeo address becomes a player.
- **Snippets:** a fenced block with a language, plus any of `title="hook.c"`, `mark=3,5-7`,
  `file=hook.c` (read from a file) and `lines=10-20` (keep only these). `numbers` shows line numbers and
  `fold` hides the code until its title is clicked.
- **Boxes:** `> [!NOTE] Optional title`, then the text on lines that start with `>`. Also `TIP`, `IMPORTANT`,
  `WARNING`, `CAUTION` and `CHALLENGE`; add more in `config/text.cfg`.
- **Side by side:** images in one paragraph share a row and the last caption.
- **Blocks,** alone on a line: `{{list posts}}`, `{{list posts 10}}`, `{{cards projects}}`,
  `{{index docs}}`, `{{people team}}`, `{{series}}`, `{{tags}}`.
- **HTML** passes straight through. An `<img>` written this way is not converted, and keeps its metadata.

**Several authors:** set `author_folder: people` and add one file per person there. They can have a
`role`, an `avatar`, and any network from `config/socials.cfg`. Posts then take `author: ann, bob`.

**One page only:** next to `page.md`, `page.css` is added after the main stylesheet, and `page.nav`,
`page.footer` and `page.template` replace the shared ones.

**Private files:** names starting with `.` or `_`, and symlinks, are never published. Nor is anything
in a draft's own folder. A draft that is a single file hides only itself, not the files beside it.

## Standards

Every build checks every page for what [Lighthouse](https://developer.chrome.com/docs/lighthouse)
marks down and a static page can get wrong: page weight, blocking scripts and styles, images without
sizes or descriptions, skipped heading levels, unreadable colours, vague link text, missing page
descriptions. A page that fails stops the build. While previewing, the same problems are warnings.

This does not replace running Lighthouse, which measures the page in a real browser. For a page that
needs an exception, set `standards: warn` in `site.cfg`; `page_budget` sets the weight limit.

Broken links, missing files and misspelled settings also stop the build, naming the file. `public/`
always keeps the last good version.

## Working on unclank

    cargo fmt
    cargo clippy --profile fast --all-targets -- -D warnings
    cargo test --profile fast

All three run on every push, on Linux, macOS and Windows. Commit messages follow
[Conventional Commits](https://www.conventionalcommits.org): `feat: add a gallery block`.

To publish a release, change `version` in `Cargo.toml`, commit, and push a matching tag such as
`v0.2.0`. GitHub builds the programs and publishes them.

`defaults/` holds the built-in files and `starter/` what `unclank init` writes. A new file in either
has to be listed in `src/files.rs`.

## License

[MIT](LICENSE)
