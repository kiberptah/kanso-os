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
fn space_prediction_counts_only_selected_outputs_once() {
    let (tmp, input, _) = fixture();
    fs::write(input.join("empty/nested"), b"abc").unwrap();
    let path = create(
        &[input],
        &tmp.path().join("bundle.zip"),
        &Options::default(),
        &mut Job::default(),
    )
    .unwrap();
    let mut items = contents(&path, "", &Job::default()).unwrap();
    assert_eq!(predicted_size(&items, &[]), 19);
    let nested = PathBuf::from("sample/empty/nested");
    assert_eq!(
        predicted_size(&items, &["sample/empty".into(), nested.clone()]),
        3
    );
    items.iter_mut().find(|i| i.path == nested).unwrap().size = None;
    assert_eq!(predicted_size(&items, &[]), 16);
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
        assert!(probe(&path, job).unwrap().is_none(), "{format}");
        unlock(&path, &opts.password, job).unwrap();
        test(&path, &opts.password, job).unwrap();
        for pw in ["", "wrong"] {
            assert!(unlock(&path, pw, job).is_err(), "{format}");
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
    let archive = home.join("extract.zip");
    create(
        std::slice::from_ref(&file),
        &archive,
        &Options::default(),
        &mut Job::default(),
    )
    .unwrap();
    fs::write(&file, "keep this").unwrap();
    let mut extract_job = Job::default();
    extract_job.resolve = Some(Box::new(|_, can| {
        assert!(can);
        Ok((Conflict::Replace, false))
    }));
    let extraction = Options {
        separate: false,
        ..Default::default()
    };
    assert!(extract(&archive, &home, &extraction, &mut extract_job).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"keep this");
    fs::remove_file(&trash).unwrap();
    extract(&archive, &home, &extraction, &mut extract_job).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"example");
    assert_eq!(fs::read(trash.join("files/input")).unwrap(), b"keep this");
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

#[test]
fn independent_entries_obey_selected_budget() {
    for ext in ["zip", "7z", "tar", "tar.gz"] {
        let (t, input, dest) = fixture();
        fs::write(input.join("aaa"), vec![42; 128 * 1024]).unwrap();
        let archive = t.path().join(format!("a.{ext}"));
        let mut j = Job::default();
        create(&[input], &archive, &Options::default(), &mut j).unwrap();
        j.limit = 16;
        let mut opts = Options {
            selected: vec!["sample/-note".into()],
            ..Default::default()
        };
        extract(&archive, &dest, &opts, &mut j).unwrap_or_else(|e| panic!("{ext}: {e:#}"));
        assert_eq!(
            fs::read(dest.join("sample/-note")).unwrap(),
            b"archive contents"
        );
        assert!(!dest.join("sample/aaa").exists());
        assert!(test(&archive, "", &mut j).is_err());
        opts.selected.push("missing".into());
        assert!(extract(&archive, &dest, &opts, &mut j).is_err());
    }
}

#[test]
fn nested_edits_preserve_inputs_and_reject_collisions() {
    let (t, input, dest) = fixture();
    let archive = t.path().join("a.zip");
    let j = &mut Job::default();
    create(&[input], &archive, &Options::default(), j).unwrap();
    let original = fs::read(&archive).unwrap();
    let mut edit = Change {
        folder: "sample".into(),
        name: Some("nested".into()),
        ..Default::default()
    };
    let a = change(&archive, &edit, "", None, j).unwrap();
    let extra = t.path().join("extra");
    fs::write(&extra, "new").unwrap();
    edit = Change {
        folder: "sample/nested".into(),
        add: vec![extra.clone()],
        ..Default::default()
    };
    let b = change(&a, &edit, "", None, j).unwrap();
    assert!(change(&b, &edit, "", None, j).is_err());
    edit.add.clear();
    edit.rename = Some("sample/nested/extra".into());
    for name in ["..", "/bad", "../bad", "extra", ""] {
        edit.name = Some(name.into());
        assert!(change(&b, &edit, "", None, j).is_err());
    }
    edit.name = Some("renamed".into());
    let c = change(&b, &edit, "", None, j).unwrap();
    extract(&c, &dest, &Options::default(), j).unwrap();
    assert_eq!(
        fs::read(dest.join("sample/nested/renamed")).unwrap(),
        b"new"
    );
    assert_eq!(fs::read(extra).unwrap(), b"new");
    assert_eq!(fs::read(archive).unwrap(), original);
}

#[test]
fn conflicts_skip_all_cancel_and_recheck() {
    let (t, input, dest) = fixture();
    let a = t.path().join("a.zip");
    let j = &mut Job::default();
    let opts = Options {
        separate: false,
        ..Default::default()
    };
    create(&[input.join("-note"), input.join("zero")], &a, &opts, j).unwrap();
    for p in ["-note", "zero"] {
        fs::write(dest.join(p), "old").unwrap()
    }
    j.resolve = Some(Box::new(|p, can| {
        assert!(can && p.ends_with("-note"));
        Ok((Conflict::Skip, true))
    }));
    assert!(extract(&a, &dest, &opts, j).unwrap().is_empty());
    assert_eq!(j.skipped, 2);
    let j = &mut Job::default();
    j.resolve = Some(Box::new(|_, _| anyhow::bail!("Cancelled")));
    assert!(extract(&a, &dest, &opts, j).is_err());
    assert_eq!(fs::read(dest.join("-note")).unwrap(), b"old");
    j.resolve = Some(Box::new(|p, _| {
        fs::write(p, "new occupant")?;
        Ok((Conflict::Replace, false))
    }));
    assert!(extract(&a, &dest, &opts, j).is_err());
    assert_eq!(fs::read(dest.join("-note")).unwrap(), b"new occupant");
    assert_eq!(fs::read_dir(dest).unwrap().count(), 2);
}

#[test]
fn paused_job_can_resume_or_cancel() {
    for cancel in [true, false] {
        let (t, input, _) = fixture();
        let dest = t.path().join("paused.7z");
        let j = Job::default();
        let (pause, stop) = (j.paused.clone(), j.cancel.clone());
        pause.store(true, Ordering::Relaxed);
        let out = dest.clone();
        let handle = std::thread::spawn(move || {
            let mut j = j;
            create(&[input], &out, &Options::default(), &mut j)
        });
        std::thread::sleep(std::time::Duration::from_millis(90));
        assert!(!handle.is_finished() && !dest.exists());
        if cancel {
            stop.store(true, Ordering::Relaxed)
        } else {
            pause.store(false, Ordering::Relaxed)
        }
        assert_eq!(handle.join().unwrap().is_err(), cancel);
        assert_eq!(dest.exists(), !cancel);
    }
}
