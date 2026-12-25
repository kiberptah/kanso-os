mod browser;
mod conflict;
mod forms;
mod queue;
mod transfer;
mod window;

use anyhow::{bail, ensure, Result};
use engine::{Job, Options};
use kanso_archives_core as engine;

const HELP: &str = "Kanso Archives
  kanso-archives [ARCHIVE]
  kanso-archives --auto-extract [ARCHIVE]
  kanso-archives --compress FOLDER INPUT...
  kanso-archives --extract-here FOLDER ARCHIVE...
  kanso-archives --extract-to FOLDER ARCHIVE...
  kanso-archives --quick-zip FOLDER INPUT...
  kanso-archives --quick-extract FOLDER ARCHIVE...
  kanso-archives --quick-test FOLDER ARCHIVE...
  kanso-archives --check | --list ARCHIVE | --test ARCHIVE
  kanso-archives [--volume-mib N] --create OUTPUT INPUT...
  kanso-archives [--replace-original] --add ARCHIVE INPUT...
  kanso-archives [--replace-original] --omit ARCHIVE MEMBER...
  kanso-archives --extract-selected FOLDER ARCHIVE MEMBER...
  kanso-archives --extract FOLDER ARCHIVE...
  kanso-archives --dry-run INPUT...
Prefix operations with --password-stdin to read a password privately or
--limit-gib N to change the 64 GiB decode limit. Edits keep both files
unless --replace-original explicitly sends the old archive to Trash.";
fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let mut opts = Options::default();
    let job = &mut Job::default();
    let mut replace = false;
    loop {
        if args.next_if(|v| v == "--password-stdin").is_some() {
            std::io::stdin().read_line(&mut opts.password)?;
            opts.password
                .truncate(opts.password.trim_end_matches(['\r', '\n']).len());
            ensure!(
                !opts.password.is_empty(),
                "Expected a password on standard input"
            );
        } else if args.next_if(|v| v == "--replace-original").is_some() {
            replace = true
        } else if let Some(option) = args.next_if(|v| v == "--limit-gib" || v == "--volume-mib") {
            let value = args
                .next()
                .and_then(|n| n.to_str()?.parse::<u64>().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| anyhow::anyhow!("Expected a positive whole number"))?;
            if option == "--limit-gib" {
                job.limit = value
                    .checked_mul(1 << 30)
                    .ok_or_else(|| anyhow::anyhow!("Limit too large"))?;
            } else {
                opts.volume_size = Some(
                    value
                        .checked_mul(1 << 20)
                        .ok_or_else(|| anyhow::anyhow!("Volume too large"))?,
                );
            }
        } else {
            break;
        }
    }
    let mode = args
        .next_if(|v| v.as_encoded_bytes().starts_with(b"--"))
        .unwrap_or_default();
    ensure!(
        !replace || mode == "--add" || mode == "--omit",
        "--replace-original requires --add or --omit"
    );
    ensure!(
        opts.volume_size.is_none() || mode == "--create",
        "--volume-mib requires --create"
    );
    let members = if mode == "--omit" {
        1
    } else if mode == "--extract-selected" {
        2
    } else {
        usize::MAX
    };
    let paths = args
        .enumerate()
        .map(|(index, p)| {
            if index >= members {
                Ok(p.into())
            } else {
                std::path::absolute(p)
            }
        })
        .collect::<std::io::Result<Vec<_>>>()?;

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
            for archive in &engine::unique_archives(archives) {
                for result in engine::extract(archive, folder, &opts, job)? {
                    println!("{}", result.display());
                }
            }
        }
        ("--extract-selected", [folder, archive, members @ ..]) if !members.is_empty() => {
            opts.selected = members.to_vec();
            for result in engine::extract(archive, folder, &opts, job)? {
                println!("{}", result.display());
            }
        }
        (op @ ("--add" | "--omit"), [archive, changes @ ..]) if !changes.is_empty() => {
            let consent = if replace {
                Some(engine::Replacement::capture(archive)?)
            } else {
                None
            };
            let (add, omit): (&[_], &[_]) = if op == "--add" {
                (changes, &[])
            } else {
                (&[], changes)
            };
            println!(
                "{}",
                engine::edit(archive, add, omit, &opts.password, consent, job)?.display()
            );
        }
        ("--auto-extract", [path]) if opts.password.is_empty() => {
            let folder = path
                .parent()
                .ok_or_else(|| anyhow::anyhow!("Expected an archive file"))?;
            window::launch("--extract-here", vec![folder.to_owned(), path.clone()])?
        }
        ("--auto-extract", [])
        | ("", [] | [_])
        | (
            "--compress" | "--extract-here" | "--extract-to" | "--quick-zip" | "--quick-test"
            | "--quick-extract",
            [_, _, ..],
        ) if opts.password.is_empty() => window::launch(mode.to_str().unwrap(), paths)?,
        _ => bail!("{HELP}"),
    }
    Ok(())
}
