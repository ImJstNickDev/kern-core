use crate::Result;
use anyhow::{anyhow, ensure};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryDoc {
    pub schema: u32,
    pub registry: RegistryMeta,
    pub index: IndexLocation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<toml::Table>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub maintainer: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexLocation {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub schema: u32,
    pub package: IndexPackage,
    pub tracking: Tracking,
    #[serde(default)]
    pub releases: Vec<Release>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<toml::Table>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexPackage {
    pub name: String,
    pub path: String,
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tracking {
    pub default: String,
    #[serde(default)]
    pub branches: Vec<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default = "git_distribution")]
    pub default_distribution: String,
}
fn git_distribution() -> String {
    "git".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub commit: String,
    pub path: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub yanked: bool,
    pub git_source: bool,
    pub kern: String,
    pub runtime_api: u32,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub platform: String,
    pub provider: String,
    pub asset: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub package: PackageMeta,
    pub compatibility: Compatibility,
    pub runtime: Runtime,
    pub commands: Vec<CommandDef>,
    #[serde(default)]
    pub dependencies: Dependencies,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub examples: Vec<Example>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<toml::Table>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compatibility {
    pub kern: String,
    pub runtime_api: u32,
    pub os: Vec<String>,
    pub architectures: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    pub default_command: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDef {
    pub name: String,
    pub entrypoint: String,
    #[serde(default)]
    pub interactive: bool,
    #[serde(default)]
    pub description: String,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependencies {
    #[serde(default)]
    pub commands: Vec<String>,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub clipboard: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Example {
    pub args: Vec<String>,
    pub description: String,
}

pub fn valid_id(s: &str) -> bool {
    let ascii = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !s.is_empty()
        && s.len() <= 64
        && ascii(s.as_bytes()[0])
        && s.bytes().all(|c| ascii(c) || b"._-".contains(&c))
}
pub fn safe_path(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && s.len() <= 4096
            && !s.contains(['\\', ':'])
            && !s.chars().any(char::is_control)
            && s.split('/').all(|c| !c.is_empty()
                && c.len() <= 255
                && c != "."
                && c != ".."
                && !c.eq_ignore_ascii_case(".git")),
        "CATALOG_INVALID: invalid relative path"
    );
    Ok(())
}
pub(crate) fn valid_ref(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && s != "@"
        && !s.starts_with('-')
        && !s.starts_with("refs/")
        && s != "HEAD"
        && !s.ends_with('.')
        && !s.contains("..")
        && !s.contains("@{")
        && s.bytes()
            .all(|c| c > 32 && c != 127 && !b"~^:?*[\\".contains(&c))
        && s.split('/')
            .all(|c| !c.is_empty() && !c.starts_with('.') && !c.ends_with(".lock"))
        && !s.chars().any(char::is_control)
}
pub(crate) fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && lower_hex(s)
}
fn lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    ensure!(
        bytes.len() <= 1024 * 1024,
        "CATALOG_INVALID: metadata exceeds size limit"
    );
    let src = std::str::from_utf8(bytes)
        .map_err(|_| anyhow!("CATALOG_INVALID: invalid UTF-8 metadata"))?;
    let value: toml::Value =
        toml::from_str(src).map_err(|_| anyhow!("CATALOG_INVALID: invalid TOML"))?;
    let schema = value
        .get("schema")
        .and_then(|n| n.as_integer())
        .ok_or_else(|| anyhow!("CATALOG_INVALID: schema is required"))?;
    ensure!(schema == 1, "SCHEMA_UNSUPPORTED: expected schema 1");
    fn safe_value(v: &toml::Value) -> bool {
        match v {
            toml::Value::String(s) => !s.chars().any(char::is_control),
            toml::Value::Array(a) => a.iter().all(safe_value),
            toml::Value::Table(t) => t
                .iter()
                .all(|(k, v)| !k.chars().any(char::is_control) && safe_value(v)),
            _ => true,
        }
    }
    ensure!(
        safe_value(&value),
        "CATALOG_INVALID: control character in metadata"
    );
    value
        .try_into()
        .map_err(|_| anyhow!("CATALOG_INVALID: invalid, unknown or missing metadata field"))
}
pub fn parse_registry(bytes: &[u8]) -> Result<RegistryDoc> {
    let mut r: RegistryDoc = parse(bytes)?;
    let id = uuid::Uuid::parse_str(&r.registry.id)
        .map_err(|_| anyhow!("CATALOG_INVALID: invalid registry UUID"))?;
    ensure!(
        !id.is_nil() && !r.registry.name.trim().is_empty() && r.index.path == "index",
        "CATALOG_INVALID: invalid registry identity or index location"
    );
    r.registry.id = id.to_string();
    Ok(r)
}
fn version(s: &str) -> Result<Version> {
    Version::parse(s).map_err(|_| anyhow!("CATALOG_INVALID: invalid semantic version"))
}
fn requirement(s: &str) -> Result<VersionReq> {
    VersionReq::parse(s).map_err(|_| anyhow!("CATALOG_INVALID: invalid Kern version requirement"))
}
fn unique<T: Ord>(values: &[T]) -> bool {
    values.iter().collect::<BTreeSet<_>>().len() == values.len()
}
fn platform(s: &str) -> bool {
    matches!(s, "any-linux" | "linux-x86_64" | "linux-aarch64")
}
pub(crate) fn current_platform() -> String {
    format!("linux-{}", std::env::consts::ARCH)
}
pub fn parse_index(name: &str, bytes: &[u8]) -> Result<Index> {
    let i: Index = parse(bytes)?;
    ensure!(
        valid_id(name) && i.package.name == name && !i.package.description.trim().is_empty(),
        "CATALOG_INVALID: index identity or description invalid"
    );
    safe_path(&i.package.path)?;
    ensure!(
        matches!(i.tracking.default.as_str(), "branch" | "release")
            && matches!(i.tracking.default_distribution.as_str(), "git" | "artifact")
            && i.tracking.branches.iter().all(|b| valid_ref(b))
            && unique(&i.tracking.branches)
            && i.tracking
                .default_branch
                .as_ref()
                .is_none_or(|b| i.tracking.branches.contains(b))
            && (i.tracking.default != "branch" || i.tracking.default_branch.is_some())
            && (i.tracking.default != "release" || !i.releases.is_empty()),
        "CATALOG_INVALID: invalid tracking policy"
    );
    let mut versions = HashSet::new();
    let mut tags = HashSet::new();
    for r in &i.releases {
        let v = version(&r.version)?;
        ensure!(
            versions.insert(&r.version)
                && tags.insert(&r.tag)
                && v.build.is_empty()
                && r.prerelease == !v.pre.is_empty()
                && valid_ref(&r.tag)
                && oid(&r.commit),
            "CATALOG_INVALID: release identity invalid or duplicated"
        );
        safe_path(&r.path)?;
        requirement(&r.kern)?;
        ensure!(
            r.runtime_api > 0
                && !r.platforms.is_empty()
                && r.platforms.iter().all(|p| platform(p))
                && unique(&r.platforms)
                && (r.git_source || !r.artifacts.is_empty()),
            "CATALOG_INVALID: invalid release compatibility or distribution"
        );
        let mut platforms = HashSet::new();
        for a in &r.artifacts {
            ensure!(
                platform(&a.platform)
                    && (r.platforms.contains(&a.platform)
                        || r.platforms.iter().any(|p| p == "any-linux"))
                    && platforms.insert(&a.platform)
                    && a.provider == "github-release"
                    && a.size > 0
                    && a.sha256.len() == 64
                    && lower_hex(&a.sha256)
                    && !a.asset.is_empty()
                    && a.asset.len() <= 255
                    && a.asset.as_bytes()[0].is_ascii_alphanumeric()
                    && a.asset
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)),
                "CATALOG_INVALID: invalid or duplicate release artifact"
            );
        }
    }
    Ok(i)
}
pub fn validate_paths(records: &[Index]) -> Result<()> {
    let mut all: Vec<_> = records.iter().map(|i| i.package.path.as_str()).collect();
    all.sort_unstable();
    let paths: HashSet<_> = all.iter().copied().collect();
    ensure!(
        paths.len() == all.len()
            && all
                .iter()
                .all(|p| p.match_indices('/').all(|(n, _)| !paths.contains(&p[..n]))),
        "CATALOG_INVALID: overlapping package paths"
    );
    Ok(())
}
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest> {
    let m: Manifest = parse(bytes)?;
    ensure!(
        valid_id(&m.package.name) && !m.package.description.trim().is_empty(),
        "CATALOG_INVALID: invalid package metadata"
    );
    version(&m.package.version)?;
    requirement(&m.compatibility.kern)?;
    ensure!(
        m.compatibility.runtime_api > 0
            && !m.compatibility.os.is_empty()
            && !m.compatibility.architectures.is_empty(),
        "CATALOG_INVALID: incomplete compatibility metadata"
    );
    let mut names = HashSet::new();
    for c in &m.commands {
        ensure!(
            valid_id(&c.name) && names.insert(c.name.as_str()),
            "CATALOG_INVALID: invalid or duplicate command"
        );
        safe_path(&c.entrypoint)?;
    }
    ensure!(
        names.contains(m.runtime.default_command.as_str()),
        "CATALOG_INVALID: missing default command"
    );
    ensure!(
        m.dependencies.commands.iter().all(|s| !s.is_empty()
            && s.len() <= 255
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))),
        "CATALOG_INVALID: invalid external executable name"
    );
    Ok(m)
}
pub fn host_compatible(m: &Manifest) -> Result<()> {
    ensure!(
        matches_host(&m.compatibility.kern, m.compatibility.runtime_api)
            && m.compatibility.os.iter().any(|s| s == std::env::consts::OS)
            && m.compatibility
                .architectures
                .iter()
                .any(|s| s == "any" || s == std::env::consts::ARCH),
        "INCOMPATIBLE: package does not support this Kern version, OS or architecture"
    );
    Ok(())
}
pub(crate) fn matches_host(kern: &str, api: u32) -> bool {
    api == 1
        && VersionReq::parse(kern).is_ok_and(|r| {
            r.matches(&Version::parse(env!("CARGO_PKG_VERSION")).expect("package version"))
        })
}
pub fn check_release_manifest(
    r: &Release,
    name: &str,
    m: &Manifest,
    artifact: Option<&Artifact>,
) -> Result<()> {
    let c = &m.compatibility;
    let actual: BTreeSet<String> = c
        .architectures
        .iter()
        .filter(|_| c.os.iter().any(|s| s == "linux"))
        .map(|a| {
            if a == "any" {
                "any-linux".into()
            } else {
                format!("linux-{a}")
            }
        })
        .collect();
    let platforms_match = if let Some(asset) = artifact {
        actual.contains(&asset.platform) || actual.contains("any-linux")
    } else {
        actual.iter().all(|p| r.platforms.contains(p))
            && !actual.is_empty()
            && r.platforms
                .iter()
                .all(|p| actual.contains(p) || r.artifacts.iter().any(|a| a.platform == *p))
    };
    ensure!(
        m.package.name == name
            && m.package.version == r.version
            && requirement(&c.kern)? == requirement(&r.kern)?
            && c.runtime_api == r.runtime_api
            && platforms_match,
        "INTEGRITY_ERROR: catalog compatibility or identity differs from package manifest"
    );
    Ok(())
}
pub fn validate_payload(root: &Path) -> Result<Manifest> {
    let metadata = fs::symlink_metadata(root)?;
    ensure!(
        metadata.is_dir(),
        "INTEGRITY_ERROR: payload root must be a directory"
    );
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(root.join(&dir))? {
            let e = e?;
            let rel = dir.join(e.file_name());
            safe_path(
                rel.to_str()
                    .ok_or_else(|| anyhow!("INTEGRITY_ERROR: invalid UTF-8 path"))?,
            )?;
            let meta = fs::symlink_metadata(e.path())?;
            ensure!(
                meta.permissions().mode() & 0o7000 == 0
                    && (meta.is_dir() || (meta.is_file() && meta.nlink() == 1)),
                "INTEGRITY_ERROR: unsupported payload entry"
            );
            if meta.is_dir() {
                dirs.push(rel);
            } else if meta.len() < 2048 {
                let bytes = fs::read(e.path())?;
                ensure!(
                    !bytes.starts_with(b"version https://git-lfs.github.com/spec/v1\n")
                        && !bytes.starts_with(b"version https://git-lfs.github.com/spec/v1\r\n"),
                    "INTEGRITY_ERROR: unhydrated Git LFS object"
                );
            }
        }
    }
    let path = root.join("package.toml");
    ensure!(
        fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024),
        "CATALOG_INVALID: missing or oversized package manifest"
    );
    let m = parse_manifest(&fs::read(path)?)?;
    for c in &m.commands {
        ensure!(
            fs::metadata(root.join(&c.entrypoint))
                .is_ok_and(|f| f.is_file() && f.permissions().mode() & 0o111 != 0),
            "INTEGRITY_ERROR: command entrypoint missing or not executable"
        );
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_compatibility_ranges_and_prereleases() {
        for (range, candidate, matches) in [
            (">=1.2.0, <2", "1.3.0", true),
            ("1.2.3", "1.9.0", true),
            ("^0.2.1", "0.3.0", false),
            ("~1.2", "1.3.0", false),
            ("1.*", "1.9.3", true),
            ("=1.2.3", "1.2.4", false),
            ("*", "1.0.0-rc.2", false),
            (">=1.0.0-rc.1, <2", "1.0.0-rc.2", true),
            (">=1.0.0-rc.1, <2", "1.1.0-rc.2", false),
        ] {
            assert_eq!(
                requirement(range)
                    .unwrap()
                    .matches(&Version::parse(candidate).unwrap()),
                matches,
                "{range} / {candidate}"
            );
        }
        for range in [">=1 <2", "1 || 2", "1.0.0 - 2.0.0"] {
            assert!(requirement(range).is_err(), "{range}");
        }
    }
}
