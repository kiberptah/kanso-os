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
    let original = fs::read(&dest).unwrap();
    let extra = home.join("extra");
    fs::write(&extra, "new file").unwrap();
    let confirmed = Replacement::capture(&dest).unwrap();
    let path = edit(
        &dest,
        &[extra],
        &["input".into()],
        "",
        Some(confirmed),
        &mut Job::default(),
    )
    .unwrap();
    assert_eq!(path, dest);
    let items = contents(&dest, "", &Job::default()).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, PathBuf::from("extra"));
    assert!(fs::read_dir(trash.join("files"))
        .unwrap()
        .any(|e| fs::read(e.unwrap().path()).unwrap() == original));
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

#[test]
fn split_archives_open_from_any_part_and_fail_closed_on_a_gap() {
    for format in ["zip", "7z"] {
        let (tmp, input, out) = fixture();
        let opts = Options {
            volume_size: Some(64),
            password: "private".into(),
            ..Options::default()
        };
        let first = create(
            &[input],
            &tmp.path().join(format!("notes.{format}")),
            &opts,
            &mut Job::default(),
        )
        .unwrap();
        let second = first.with_extension("002");
        assert_eq!(first_volume(&second), first);
        assert_eq!(
            unique_archives(&[first.clone(), second.clone()]),
            std::slice::from_ref(&first)
        );
        assert_eq!(second.metadata().unwrap().len(), 64);
        assert!(!editable(&second));
        extract(&second, &out, &opts, &mut Job::default()).unwrap();
        assert_eq!(
            fs::read(out.join("sample/-note")).unwrap(),
            b"archive contents"
        );
        fs::remove_file(&second).unwrap();
        assert!(extract(&first, &out, &opts, &mut Job::default()).is_err());
        assert_eq!(fs::read_dir(out).unwrap().count(), 1);
    }
}

#[test]
fn limits_apply_to_streamed_bytes_even_with_unknown_size() {
    let (tmp, input, out) = fixture();
    let opts = Options::default();
    let path = create(
        &[input.join("-note")],
        &tmp.path().join("note.gz"),
        &opts,
        &mut Job::default(),
    )
    .unwrap();
    let mut job = Job::default();
    job.limit = 3;
    assert!(contents(&path, "", &job).is_ok());
    assert!(extract(&path, &out, &opts, &mut job).is_err());
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    job.limit = 16;
    extract(&path, &out, &opts, &mut job).unwrap();
    assert_eq!(
        fs::read(out.join("note/note")).unwrap(),
        b"archive contents"
    );
}

#[test]
fn failed_revision_preserves_original() {
    let (tmp, input, _) = fixture();
    let job = &mut Job::default();
    let path = create(
        &[input],
        &tmp.path().join("notes.zip"),
        &Options::default(),
        job,
    )
    .unwrap();
    let original = fs::read(&path).unwrap();
    let consent = Some(Replacement::capture(&path).unwrap());
    assert!(edit(&path, &[], &["missing".into()], "", consent, job).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    let consent = Some(Replacement::capture(&path).unwrap());
    job.cancel.store(true, Ordering::Relaxed);
    assert!(edit(&path, &[], &["sample/zero".into()], "", consent, job).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
}
