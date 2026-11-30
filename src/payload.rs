//! Canonical package bytes and bounded tar.gz I/O.
use crate::Result;
use anyhow::{Context as _, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rustix::fs::{Mode, OFlags, mkdirat, openat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::os::fd::OwnedFd;
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};
use tar::{Archive, Builder, Header};
use walkdir::WalkDir;
fn root_fd(path: &Path) -> Result<OwnedFd> {
    Ok(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?)
}
fn parent_fd(root: &Path, name: &str, create: bool) -> Result<OwnedFd> {
    let mut dir = root_fd(root)?;
    for part in name.split('/').take(name.split('/').count() - 1) {
        if create {
            match mkdirat(&dir, part, Mode::RWXU) {
                Err(Errno::EXIST) | Ok(()) => {}
                Err(e) => return Err(e.into()),
            }
        }
        dir = openat(
            &dir,
            part,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
    }
    Ok(dir)
}
fn open_source(root: &Path, name: &str) -> Result<(File, bool)> {
    let f = File::from(openat(
        parent_fd(root, name, false)?,
        name.rsplit('/').next().unwrap(),
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?);
    let m = f.metadata()?;
    ensure!(
        m.is_file() && m.mode() & 0o7000 == 0 && m.nlink() == 1,
        "INTEGRITY_ERROR: unsafe payload file"
    );
    Ok((f, m.mode() & 0o111 != 0))
}
fn create_entry(root: &Path, name: &str, dir: bool, exec: bool) -> Result<Option<File>> {
    let parent = parent_fd(root, name, true)?;
    let leaf = name.rsplit('/').next().unwrap();
    if dir {
        match mkdirat(&parent, leaf, Mode::RWXU) {
            Err(Errno::EXIST) | Ok(()) => {}
            Err(e) => return Err(e.into()),
        }
        openat(
            &parent,
            leaf,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        return Ok(None);
    }
    Ok(Some(
        openat(
            &parent,
            leaf,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            if exec {
                Mode::RWXU
            } else {
                Mode::RUSR | Mode::WUSR
            },
        )?
        .into(),
    ))
}

fn files(root: &Path, max_bytes: u64, max_files: usize) -> Result<Vec<String>> {
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "INTEGRITY_ERROR: expected package directory"
    );
    let mut out = Vec::new();
    let mut total = 0u64;
    for e in WalkDir::new(root).min_depth(1).follow_links(false) {
        let e = e?;
        let name = e
            .path()
            .strip_prefix(root)?
            .to_str()
            .context("INTEGRITY_ERROR: path encoding")?;
        crate::registry::safe_path(name)?;
        if e.file_type().is_dir() {
            continue;
        }
        ensure!(
            e.file_type().is_file(),
            "INTEGRITY_ERROR: only regular files are permitted"
        );
        let m = e.metadata()?;
        ensure!(
            m.is_file() && m.mode() & 0o7000 == 0 && m.nlink() == 1,
            "INTEGRITY_ERROR: unsafe file mode or hardlink"
        );
        total = total
            .checked_add(m.len())
            .context("INTEGRITY_ERROR: payload overflow")?;
        ensure!(
            out.len() < max_files && total <= max_bytes,
            "INTEGRITY_ERROR: working-tree package exceeds size limit"
        );
        out.push(name.to_owned());
    }
    out.sort_unstable();
    Ok(out)
}

pub fn check_limits(root: &Path, limits: crate::registry::Limits) -> Result<()> {
    files(root, limits.payload_bytes, limits.files)?;
    Ok(())
}

pub fn digest(root: &Path) -> Result<String> {
    let mut h = Sha256::new();
    h.update(b"KERN-PAYLOAD-V1\0");
    for name in files(root, u64::MAX, usize::MAX)? {
        let (mut f, exec) = open_source(root, &name)?;
        h.update((name.len() as u32).to_be_bytes());
        h.update(name.as_bytes());
        h.update([u8::from(exec)]);
        let len = f.metadata()?.len();
        h.update(len.to_be_bytes());
        ensure!(
            io::copy(&mut Read::by_ref(&mut f).take(len + 1), &mut h)? == len,
            "INTEGRITY_ERROR: payload changed during digest"
        );
    }
    Ok(hex::encode(h.finalize()))
}

pub fn copy(src: &Path, dst: &Path) -> Result<()> {
    for name in files(src, u64::MAX, usize::MAX)? {
        let (mut f, exec) = open_source(src, &name)?;
        let mut out = create_entry(dst, &name, false, exec)?.unwrap();
        io::copy(&mut f, &mut out)?;
        out.sync_all()?;
    }
    Ok(())
}

pub fn pack(root: &Path, out: &Path) -> Result<()> {
    let root = root.canonicalize()?;
    let parent = out
        .parent()
        .filter(|v| !v.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !parent.starts_with(&root),
        "INTEGRITY_ERROR: output must be outside the package"
    );
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut ar = Builder::new(GzEncoder::new(tmp.as_file_mut(), Compression::default()));
    for name in files(&root, u64::MAX, usize::MAX)? {
        let (mut f, exec) = open_source(&root, &name)?;
        let mut h = Header::new_gnu();
        h.set_size(f.metadata()?.len());
        h.set_mode(if exec { 0o755 } else { 0o644 });
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        ar.append_data(&mut h, name, &mut f)?;
    }
    ar.into_inner()?.finish()?.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(out)?;
    Ok(())
}

pub fn unpack(archive: &Path, dst: &Path, max_bytes: u64, max_files: usize) -> Result<()> {
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut ar = Archive::new(
        GzDecoder::new(File::open(archive)?).take(
            max_bytes
                .saturating_add((max_files as u64).saturating_mul(8192))
                .saturating_add(1024),
        ),
    );
    for item in ar.entries()? {
        let mut e = item?;
        let is_dir = e.header().entry_type().is_dir();
        let bytes = e.path_bytes();
        let name = std::str::from_utf8(&bytes)?;
        let name = if is_dir {
            name.strip_suffix('/').unwrap_or(name)
        } else {
            name
        };
        crate::registry::safe_path(name)?;
        ensure!(
            seen.len() < max_files && seen.insert(name.to_owned()),
            "INTEGRITY_ERROR: duplicate path or entry limit"
        );
        let mode = e.header().mode()?;
        ensure!(
            mode & 0o7000 == 0 && (is_dir || e.header().entry_type().is_file()),
            "INTEGRITY_ERROR: unsupported archive entry"
        );
        total = total
            .checked_add(e.size())
            .context("INTEGRITY_ERROR: size overflow")?;
        ensure!(total <= max_bytes, "INTEGRITY_ERROR: extracted size limit");
        if let Some(mut out) = create_entry(dst, name, is_dir, mode & 0o111 != 0)? {
            let expected = e.size();
            ensure!(
                io::copy(&mut e, &mut out)? == expected,
                "INTEGRITY_ERROR: truncated file"
            );
            out.sync_all()?;
        }
    }
    Ok(())
}
