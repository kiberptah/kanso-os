//! Each launch can run independently. Locked tickets in the session runtime
//! directory bound concurrent work without requiring a resident service.
use crate::Job;
use anyhow::{Context, Result};
use std::{
    fs::{self, File},
    path::Path,
    thread,
    time::Duration,
};
use tempfile::NamedTempFile;

pub fn enter(root: &Path, job: &Job) -> Result<NamedTempFile> {
    let dir = root.join("kanso-archives");
    fs::create_dir_all(&dir).context("Cannot open the archive job queue")?;
    // Serialize registration so a later launch cannot mistake an earlier
    // ticket for an abandoned job in the gap between creation and locking.
    let registration = File::open(&dir)?;
    registration.lock()?;
    let ticket = tempfile::Builder::new()
        .prefix(&format!("job-{:020}-", gtk::glib::monotonic_time()))
        .tempfile_in(&dir)?;
    ticket.as_file().lock()?;
    drop(registration);
    loop {
        job.check()?;
        let mut ahead = 0;
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.as_path() >= ticket.path()
                || !path
                    .file_name()
                    .unwrap()
                    .as_encoded_bytes()
                    .starts_with(b"job-")
            {
                continue;
            }
            let other = match File::open(path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            match other.try_lock() {
                Err(std::fs::TryLockError::WouldBlock) => ahead += 1,
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
                Ok(()) => {} // A previous process exited unexpectedly.
            }
        }
        if ahead < 2 {
            return Ok(ticket);
        }
        (job.progress)(&format!("Queued • {ahead} earlier jobs"), 0, 0);
        thread::sleep(Duration::from_millis(120));
    }
}
#[test]
fn two_slots_then_fifo_and_cancel() {
    use std::sync::{atomic::Ordering, mpsc};
    let dir = tempfile::tempdir().unwrap();
    let j = Job::default();
    let first = enter(dir.path(), &j).unwrap();
    let _second = enter(dir.path(), &j).unwrap();
    for cancel in [true, false] {
        let path = dir.path().to_owned();
        let mut j = Job::default();
        let stop = j.cancel.clone();
        let (tx, rx) = mpsc::channel();
        j.progress = Box::new(move |s, _, _| {
            let _ = tx.send(s.to_owned());
        });
        let handle = thread::spawn(move || enter(&path, &j));
        assert!(rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .contains("Queued"));
        if cancel {
            stop.store(true, Ordering::Relaxed)
        } else {
            first.as_file().unlock().unwrap()
        }
        assert_eq!(handle.join().unwrap().is_err(), cancel);
    }
}
