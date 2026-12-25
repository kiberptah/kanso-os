use kanso_archives_core::*;
use std::{fs, os::unix::fs::symlink, path::PathBuf, sync::atomic::Ordering};
fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("sample");
    let dest = temp.path().join("output");
    fs::create_dir_all(input.join("empty")).unwrap();
    fs::create_dir(&dest).unwrap();
    fs::write(input.join("-note"), b"archive contents").unwrap();
    fs::write(input.join("zero"), []).unwrap();
    (temp, input, dest)
}
#[test]
fn all_formats_round_trip() {
    for format in FORMATS {
        let (t, input, dest) = fixture();
        let raw = matches!(*format, "gz" | "xz" | "bz2" | "zst");
        let source = if raw { input.join("-note") } else { input };
        let out = t.path().join(format!("bundle.{format}"));
        let opts = Options {
            separate: false,
            ..Default::default()
        };
        let job = &mut Job::default();
        create(&[source], &out, &opts, job).unwrap_or_else(|e| panic!("{format}: {e:#}"));
        test(&out, "", job).unwrap_or_else(|e| panic!("{format}: {e:#}"));
        extract(&out, &dest, &opts, job).unwrap_or_else(|e| panic!("{format}: {e:#}"));
        let note = if raw {
            dest.join("bundle")
        } else {
            assert!(dest.join("sample/empty").is_dir(), "{format}");
            assert!(dest.join("sample/zero").is_file(), "{format}");
            dest.join("sample/-note")
        };
        assert_eq!(fs::read(note).unwrap(), b"archive contents");
    }
}
#[test]
fn password_required_and_wrong_password_leaves_no_files() {
    for format in ["zip", "7z"] {
        let (t, input, dest) = fixture();
        let mut opts = Options {
            password: "two words".into(),
            ..Default::default()
        };
        let job = &mut Job::default();
        let path = create(
            &[input],
            &t.path().join(format!("private.{format}")),
            &opts,
            job,
        )
        .unwrap();
        test(&path, &opts.password, job).unwrap();
        for pw in ["", "wrong"] {
            opts.password = pw.into();
            assert!(extract(&path, &dest, &opts, job).is_err(), "{format}");
            assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
        }
    }
}
#[test]
fn cancelled_job_and_dangling_destination() {
    let (t, input, dest) = fixture();
    let job = &mut Job::default();
    let opts = Options::default();
    let out = t.path().join("bundle.zip");
    symlink("absent", &out).unwrap();
    let archive = create(&[input], &out, &opts, job).unwrap();
    assert_eq!(archive, t.path().join("bundle 2.zip"));
    assert!(out.is_symlink());
    let flag = job.cancel.clone();
    job.progress = Box::new(move |_, done, _| {
        if done > 0 {
            flag.store(true, Ordering::Relaxed)
        }
    });
    assert!(extract(&archive, &dest, &opts, job).is_err());
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
}
#[test]
fn selection_revision_and_collision() {
    let (t, input, dest) = fixture();
    let job = &mut Job::default();
    let mut opts = Options::default();
    let out = create(&[input], &t.path().join("bundle.tar.gz"), &opts, job).unwrap();
    let original = fs::read(&out).unwrap();
    let extra = t.path().join("extra");
    fs::write(&extra, "extra").unwrap();
    let revised = revise(&out, &[extra], &["sample/zero".into()], "", job).unwrap();
    assert_eq!(fs::read(&out).unwrap(), original);
    let list = contents(&revised, "", job).unwrap();
    assert!(list.iter().any(|i| i.path.to_str() == Some("extra")));
    assert!(!list.iter().any(|i| i.path.ends_with("zero")));
    opts.selected = vec!["sample/-note".into()];
    opts.flatten = true;
    opts.separate = false;
    fs::write(dest.join("-note"), "original").unwrap();
    extract(&revised, &dest, &opts, job).unwrap();
    assert_eq!(fs::read(dest.join("-note 2")).unwrap(), b"archive contents");
    assert_eq!(fs::read(dest.join("-note")).unwrap(), b"original");
    assert!(!dest.join("extra").exists());
}
#[test]
fn rejects_corruption_links_and_invalid_formats() {
    let (t, input, dest) = fixture();
    let job = &mut Job::default();
    let opts = Options::default();
    symlink("/", input.join("link")).unwrap();
    assert!(create(&[input], &t.path().join("unsafe.zip"), &opts, job).is_err());
    let bad = t.path().join("bad.zip");
    fs::write(&bad, b"damaged").unwrap();
    assert!(extract(&bad, &dest, &opts, job).is_err());
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
}

#[test]
fn changed_replacement_is_left_intact() {
    let (t, input, _) = fixture();
    let dest = t.path().join("existing.zip");
    fs::write(&dest, "before").unwrap();
    let opts = Options {
        replace: Some(Replacement::capture(&dest).unwrap()),
        ..Default::default()
    };
    fs::rename(&dest, t.path().join("previous")).unwrap();
    fs::write(&dest, "new occupant").unwrap();
    assert!(create(&[input], &dest, &opts, &mut Job::default()).is_err());
    assert_eq!(fs::read(dest).unwrap(), b"new occupant");
}

#[test]
#[ignore = "requires isolated home and Trash"]
fn recoverable_replace() {
    let runtime = std::env::var_os("KANSO_ISOLATED_SESSION").unwrap();
    assert_eq!(runtime, std::env::var_os("XDG_RUNTIME_DIR").unwrap());
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let trash = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap()).join("Trash");
    let file = home.join("input");
    let dest = home.join("previous.zip");
    fs::write(&file, "example").unwrap();
    fs::write(&dest, "original").unwrap();
    let opts = Options {
        replace: Some(Replacement::capture(&dest).unwrap()),
        ..Default::default()
    };
    fs::write(&trash, "simulate unavailable Trash").unwrap();
    let result = create(
        std::slice::from_ref(&file),
        &dest,
        &opts,
        &mut Job::default(),
    );
    assert!(result.unwrap_err().to_string().contains("Trash"));
    assert_eq!(fs::read(&dest).unwrap(), b"original");
    fs::remove_file(&trash).unwrap();
    create(&[file], &dest, &opts, &mut Job::default()).unwrap();
    assert_eq!(
        fs::read(trash.join("files/previous.zip")).unwrap(),
        b"original"
    );
    assert!(trash.join("info/previous.zip.trashinfo").is_file());
    test(&dest, "", &mut Job::default()).unwrap();
}

#[test]
fn drag_exports_only_selected_members_and_cleans_up() {
    let (t, input, _) = fixture();
    let job = &mut Job::default();
    let archive = create(
        &[input],
        &t.path().join("demo.zip"),
        &Options::default(),
        job,
    )
    .unwrap();
    let export = export(&archive, vec!["sample/-note".into()], String::new(), job).unwrap();
    let file = export.paths[0].clone();
    assert_eq!(fs::read(&file).unwrap(), b"archive contents");
    assert!(!file.with_file_name("zero").exists());
    drop(export);
    assert!(!file.exists());
}
