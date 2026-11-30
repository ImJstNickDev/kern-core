use kern_core::payload;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn round_trip_keeps_executables_and_digest() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let dst = dir.path().join("out");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    fs::write(src.join("a"), "bytes").unwrap();
    fs::set_permissions(src.join("a"), fs::Permissions::from_mode(0o755)).unwrap();
    for file in ["one", "two"] {
        payload::pack(&src, &dir.path().join(file)).unwrap();
    }
    assert_eq!(
        fs::read(dir.path().join("one")).unwrap(),
        fs::read(dir.path().join("two")).unwrap()
    );
    payload::unpack(&dir.path().join("one"), &dst, 5, 1).unwrap();
    assert_eq!(
        payload::digest(&src).unwrap(),
        payload::digest(&dst).unwrap()
    );
    assert_ne!(
        fs::metadata(dst.join("a")).unwrap().permissions().mode() & 0o111,
        0
    );
}

#[test]
fn refuses_links_and_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    fs::create_dir(&src).unwrap();
    symlink("/etc/passwd", src.join("a")).unwrap();
    assert!(payload::digest(&src).is_err());
    fs::remove_file(src.join("a")).unwrap();
    fs::write(src.join("a"), "data").unwrap();
    let out = dir.path().join("out");
    fs::write(&out, "existing").unwrap();
    assert!(payload::pack(&src, &out).is_err());
    assert_eq!(fs::read(out).unwrap(), b"existing");
}

#[test]
fn archive_limits_and_entry_types_are_checked_before_publication() {
    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, EntryType, Header};
    let root = tempfile::tempdir().unwrap();
    for (case, kind, mode, count, limit, files) in [
        ("link", EntryType::Symlink, 0o644, 1, 100, 2),
        ("hardlink", EntryType::Link, 0o644, 1, 100, 2),
        ("special", EntryType::Fifo, 0o644, 1, 100, 2),
        ("mode", EntryType::Regular, 0o4755, 1, 100, 2),
        ("duplicate", EntryType::Regular, 0o644, 2, 100, 2),
        ("bytes", EntryType::Regular, 0o644, 1, 0, 2),
        ("entries", EntryType::Regular, 0o644, 1, 100, 0),
    ] {
        let file = root.path().join(format!("{case}.tar.gz"));
        let mut archive = Builder::new(GzEncoder::new(
            fs::File::create(&file).unwrap(),
            Compression::default(),
        ));
        for _ in 0..count {
            let mut header = Header::new_gnu();
            header.set_entry_type(kind);
            header.set_size(1);
            header.set_mode(mode);
            header.set_cksum();
            archive.append_data(&mut header, "name", &b"x"[..]).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap();
        let dir = root.path().join(case);
        fs::create_dir(&dir).unwrap();
        assert!(
            payload::unpack(&file, &dir, limit, files).is_err(),
            "{case}"
        );
    }
}
