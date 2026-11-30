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
/// Preserve document layout while removing terminal and bidirectional controls.
pub(crate) fn readme_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || (!c.is_control()
            && !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
        .collect()
}

fn root_fd(path: &Path) -> Result<OwnedFd> {
    Ok(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?)
}
fn entry_error(e: Errno) -> anyhow::Error {
    match e {
        Errno::NOTDIR | Errno::LOOP | Errno::EXIST => {
            anyhow::anyhow!("INTEGRITY_ERROR: conflicting payload path")
        }
        _ => e.into(),
    }
}
fn parent_fd(root: &OwnedFd, name: &str, create: bool) -> Result<OwnedFd> {
    let mut dir = root.try_clone()?;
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
        )
        .map_err(entry_error)?;
    }
    Ok(dir)
}
fn open_source(root: &Path, name: &str) -> Result<(File, bool)> {
    let f = File::from(openat(
        parent_fd(&root_fd(root)?, name, false)?,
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
pub(crate) struct StagingRoot(OwnedFd);

impl StagingRoot {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        Ok(Self(root_fd(root)?))
    }

    fn directory(&self, name: &str) -> Result<()> {
        let parent = parent_fd(&self.0, name, true)?;
        let leaf = name.rsplit('/').next().unwrap();
        match mkdirat(&parent, leaf, Mode::RWXU) {
            Err(Errno::EXIST) | Ok(()) => {}
            Err(e) => return Err(e.into()),
        }
        openat(
            &parent,
            leaf,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(entry_error)?;
        Ok(())
    }

    pub(crate) fn file(&self, name: &str, executable: bool) -> Result<File> {
        crate::registry::safe_path(name)?;
        Ok(openat(
            parent_fd(&self.0, name, true)?,
            name.rsplit('/').next().unwrap(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            if executable {
                Mode::RWXU
            } else {
                Mode::RUSR | Mode::WUSR
            },
        )
        .map_err(entry_error)?
        .into())
    }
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
    let stage = StagingRoot::open(dst)?;
    for name in files(src, u64::MAX, usize::MAX)? {
        let (mut f, exec) = open_source(src, &name)?;
        let mut out = stage.file(&name, exec)?;
        io::copy(&mut f, &mut out)?;
        out.sync_all()?;
    }
    Ok(())
}

pub fn pack(root: &Path, out: &Path) -> Result<()> {
    write_archive(root, out, u64::MAX, usize::MAX, u64::MAX)?.persist_noclobber(out)?;
    Ok(())
}

pub(crate) fn pack_validated(
    root: &Path,
    out: &Path,
    limits: crate::registry::Limits,
) -> Result<serde_json::Value> {
    let tmp = write_archive(
        root,
        out,
        limits.payload_bytes,
        limits.files,
        limits.artifact_bytes,
    )?;
    // Read back the exact bytes that will be published, including the final manifest.
    let stage = tempfile::tempdir()?;
    unpack(tmp.path(), stage.path(), limits.payload_bytes, limits.files)?;
    crate::registry::validate_payload(stage.path())?;
    let payload_digest = digest(stage.path())?;
    let mut sha = Sha256::new();
    let size = io::copy(&mut tmp.reopen()?, &mut sha)?;
    tmp.persist_noclobber(out)?;
    Ok(
        serde_json::json!({"path":out,"size":size,"sha256":hex::encode(sha.finalize()),"payload_sha256_v1":payload_digest}),
    )
}

struct LimitedOutput<'a> {
    file: &'a mut File,
    remaining: u64,
}

impl Write for LimitedOutput<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() as u64 > self.remaining {
            return Err(io::Error::other(
                "INTEGRITY_ERROR: artifact exceeds configured limit",
            ));
        }
        let written = self.file.write(buf)?;
        self.remaining -= written as u64;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn write_archive(
    root: &Path,
    out: &Path,
    max_bytes: u64,
    max_files: usize,
    max_archive: u64,
) -> Result<tempfile::NamedTempFile> {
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
    let sink = LimitedOutput {
        file: tmp.as_file_mut(),
        remaining: max_archive,
    };
    let mut ar = Builder::new(GzEncoder::new(sink, Compression::default()));
    for name in files(&root, max_bytes, max_files)? {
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
    Ok(tmp)
}

pub fn unpack(archive: &Path, dst: &Path, max_bytes: u64, max_files: usize) -> Result<()> {
    unpack_file(File::open(archive)?, dst, max_bytes, max_files)
}

pub(crate) fn unpack_file(
    archive: File,
    dst: &Path,
    max_bytes: u64,
    max_files: usize,
) -> Result<()> {
    let stage = StagingRoot::open(dst)?;
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut ar = Archive::new(
        GzDecoder::new(archive).take(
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
        if is_dir {
            stage.directory(name)?;
        } else {
            let mut out = stage.file(name, mode & 0o111 != 0)?;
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
