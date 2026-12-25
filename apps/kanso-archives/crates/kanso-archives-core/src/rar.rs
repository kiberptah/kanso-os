//! libarchive reads RAR headers but cannot decode encrypted data. Use the
//! installed decoder as a byte stream only. No member names or output paths
//! are passed to the child and the password travels through a private pipe.
use super::*;
use std::process::{Command, Stdio};

pub(super) fn read(
    path: &Path,
    password: &str,
    items: Vec<Item>,
    mut consumer: impl FnMut(Item, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    ensure!(
        !password.is_empty() && !password.contains(['\r', '\n']),
        "Enter the archive password"
    );
    ensure!(
        items
            .iter()
            .all(|item| !item.blocked && item.size.is_some()),
        "Cannot decode special RAR members"
    );
    let mut child = Command::new("/usr/bin/unrar")
        .args(["p", "-cfg-", "-inul", "-p", "--"])
        .arg(path.canonicalize()?)
        .env_remove("RAR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| -> Result<()> {
        writeln!(child.stdin.take().unwrap(), "{password}")?;
        let mut stream = child.stdout.take().unwrap();
        for item in items {
            let mut part = (&mut stream).take(item.size.unwrap());
            consumer(item, &mut part)?;
            ensure!(part.limit() == 0, "Incomplete RAR member");
        }
        ensure!(stream.read(&mut [0])? == 0, "Unexpected RAR data");
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    ensure!(
        status.success(),
        "Cannot decode RAR. Check the password and archive integrity."
    );
    Ok(())
}
