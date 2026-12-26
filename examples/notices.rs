//! Collects the licences of everything compiled into unclank, for the archives on the releases page.
//!
//!     cargo vendor --locked --versioned-dirs FOLDER
//!     cargo run --example notices FOLDER > THIRD-PARTY.md

use std::{env, error::Error, fs, path::Path};

const NAMES: [&str; 6] = [
    "license",
    "licence",
    "copying",
    "notice",
    "unlicense",
    "patents",
];

fn collect(folder: &Path, texts: &mut Vec<String>) -> Result<(), Box<dyn Error>> {
    let mut entries: Vec<_> = fs::read_dir(folder)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), texts)?;
        } else if NAMES.iter().any(|start| name.starts_with(start)) {
            texts.push(String::from_utf8_lossy(&fs::read(entry.path())?).into_owned());
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let folder = env::args()
        .nth(1)
        .ok_or("give the folder made by cargo vendor")?;
    println!("# Software included in unclank\n");
    let mut crates: Vec<_> = fs::read_dir(folder)?.collect::<Result<_, _>>()?;
    crates.sort_by_key(fs::DirEntry::file_name);
    for entry in crates {
        let manifest = fs::read_to_string(entry.path().join("Cargo.toml"))?;
        let license = manifest
            .lines()
            .find(|line| line.starts_with("license"))
            .unwrap_or("");
        println!("## {}\n\n{license}\n", entry.file_name().to_string_lossy());
        let mut texts = Vec::new();
        collect(&entry.path(), &mut texts)?;
        for text in texts {
            println!("````text\n{}\n````\n", text.trim_end());
        }
    }
    println!("{}", two_face::acknowledgement::listing().to_md());
    Ok(())
}
