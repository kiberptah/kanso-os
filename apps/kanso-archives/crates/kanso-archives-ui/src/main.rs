mod browser;
mod forms;
mod window;

use anyhow::{bail, ensure, Result};
use engine::{Job, Options};
use kanso_archives_core as engine;

const HELP: &str = "Kanso Archives
  kanso-archives [ARCHIVE]
  kanso-archives --compress FOLDER INPUT...
  kanso-archives --extract-here FOLDER ARCHIVE...
  kanso-archives --extract-to FOLDER ARCHIVE...
  kanso-archives --check | --list ARCHIVE | --test ARCHIVE
  kanso-archives --create OUTPUT INPUT...
  kanso-archives --extract FOLDER ARCHIVE...
  kanso-archives --dry-run INPUT...
Use --password-stdin before a headless operation to read one line privately.
Output conflicts always keep both files in headless mode.";
fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let mut opts = Options::default();
    if args.next_if(|v| v == "--password-stdin").is_some() {
        std::io::stdin().read_line(&mut opts.password)?;
        opts.password
            .truncate(opts.password.trim_end_matches(['\r', '\n']).len());
        ensure!(
            !opts.password.is_empty(),
            "Expected a password on standard input"
        );
    }
    let mode = args
        .next_if(|v| v.as_encoded_bytes().starts_with(b"--"))
        .unwrap_or_default();
    let paths = args
        .map(std::path::absolute)
        .collect::<std::io::Result<Vec<_>>>()?;
    let job = &mut Job::default();
    match (mode.to_str().unwrap_or("?"), paths.as_slice()) {
        ("--help", []) => println!("{HELP}"),
        ("--check", []) => println!(
            "Kanso Archives {} • {}",
            env!("CARGO_PKG_VERSION"),
            engine::FORMATS.join(", ")
        ),
        ("--list", [path]) => {
            for item in engine::contents(path, &opts.password, job)? {
                println!("{}", item.path.display())
            }
        }
        ("--test", [path]) => engine::test(path, &opts.password, job)?,
        ("--dry-run", [_, ..]) => {
            let (count, bytes) = engine::estimate(&paths, job)?;
            println!("{count} entries, {bytes} bytes");
        }
        ("--create", [output, inputs @ ..]) if !inputs.is_empty() => {
            println!("{}", engine::create(inputs, output, &opts, job)?.display())
        }
        ("--extract", [folder, archives @ ..]) if !archives.is_empty() => {
            for archive in archives {
                for result in engine::extract(archive, folder, &opts, job)? {
                    println!("{}", result.display());
                }
            }
        }
        ("", [] | [_]) | ("--compress" | "--extract-here" | "--extract-to", [_, _, ..])
            if opts.password.is_empty() =>
        {
            window::launch(mode.to_str().unwrap(), paths)?
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}
