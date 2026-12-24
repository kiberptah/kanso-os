//! Separate non-GTK process for an explicitly authorized volume scan.
use std::{io, path::PathBuf};
fn main() -> io::Result<()> {
    let path = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| io::Error::other("Expected a volume"))?,
    );
    if !kanso_drives::volumes()?.iter().any(|m| m.path == path) {
        return Err(io::Error::other("Choose a mounted local volume"));
    }
    kanso_storage_core::write_scan(&path, io::BufWriter::new(io::stdout().lock()))
}
