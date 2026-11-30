//! Typed Rust access to the same resolver, transactions and runtime as the CLI.
//!
//! ```no_run
//! use kern_core::{Context, Result};
//! use kern_core::native::{Change, PageRequest, Selection, Tracking};
//!
//! # fn main() -> Result<()> {
//! let kern = Context::open()?;
//! let installed = kern.installed_packages(&PageRequest::default())?;
//! for package in installed.items {
//!     println!("{} @ {}", package.id, package.active_revision);
//! }
//! // This source must already be trusted and publish this package and branch.
//! let selection = Selection::new("team/report", Tracking::Branch("main".into()));
//! let plan = kern.plan_change(Change::Install(selection))?;
//! if let Some(target) = &plan.preview.target {
//!     println!("{} at commit {}", target.name, target.commit);
//! }
//! // The caller can show the review to its user before choosing to apply.
//! let result = kern.apply_plan(&plan, &[])?;
//! println!("Operation {} finished", result.operation_id);
//! # Ok(()) }
//! ```

pub use crate::registry::{
    Artifact, CommandDef, Compatibility, Dependencies, Example, Manifest, PackageMeta, Permissions,
    Release, Runtime, Tracking as PublishedTracking,
};
use crate::{Context, Result};
pub use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Distribution {
    Git,
    Artifact,
}

/// A selector for a new installation or a tracking change.
#[derive(Clone, Debug, Default)]
pub enum Tracking {
    #[default]
    PublishedDefault,
    Branch(String),
    /// Change the distribution while keeping an installed release selector.
    Distribution(Distribution),
    Release {
        distribution: Option<Distribution>,
        prerelease: bool,
    },
    Fixed {
        version: Version,
        distribution: Option<Distribution>,
    },
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub id: String,
    pub tracking: Tracking,
    pub offline: bool,
    pub allow_yanked: bool,
    pub allow_rewind: bool,
}

impl Selection {
    pub fn new(id: impl Into<String>, tracking: Tracking) -> Self {
        Self {
            id: id.into(),
            tracking,
            offline: false,
            allow_yanked: false,
            allow_rewind: false,
        }
    }

    fn params(&self) -> Value {
        let mut p = json!({"id":self.id,"offline":self.offline,"allow_yanked":self.allow_yanked,"allow_rewind":self.allow_rewind});
        match &self.tracking {
            Tracking::PublishedDefault => {}
            Tracking::Distribution(distribution) => p["distribution"] = json!(distribution),
            Tracking::Branch(branch) => p["branch"] = json!(branch),
            Tracking::Release {
                distribution,
                prerelease,
            } => {
                p["release"] = json!(true);
                p["prerelease"] = json!(prerelease);
                p["distribution"] = json!(distribution);
            }
            Tracking::Fixed {
                version,
                distribution,
            } => {
                p["version"] = json!(version.to_string());
                p["distribution"] = json!(distribution);
            }
        }
        p
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Authentication {
    Public,
    Local,
    Ssh,
    Gh,
}

#[derive(Clone, Debug, Serialize)]
pub struct RepositorySource {
    pub alias: String,
    pub url: String,
    pub auth: Authentication,
    pub catalog_branch: Option<String>,
    pub expected_account: Option<String>,
    /// Use GitHub CLI for private release assets with a separate Git transport.
    #[serde(skip)]
    pub github_asset_auth: bool,
}

#[derive(Clone, Debug)]
pub enum UpdateTarget {
    Package(String),
    All,
}

/// All lifecycle changes go through `plan_change` and `apply_plan`.
#[derive(Clone, Debug)]
pub enum Change {
    Install(Selection),
    Track(Selection),
    Update {
        target: UpdateTarget,
        offline: bool,
        allow_rewind: bool,
    },
    Pin(String),
    Unpin(String),
    Rollback(String),
    Uninstall {
        id: String,
        purge: bool,
    },
    Expose {
        id: String,
        command: Option<String>,
        name: Option<String>,
    },
    Unexpose(String),
    AddRepository(RepositorySource),
    RefreshRepository(String),
    RefreshAll,
    EnableRepository(String),
    DisableRepository(String),
    RenameRepository {
        alias: String,
        new_alias: String,
    },
    RemoveRepository(String),
    CollectGarbage,
}
impl Change {
    fn wire(&self) -> (&'static str, Value) {
        match self {
            Self::Install(s) => ("packages.install", s.params()),
            Self::Track(s) => ("packages.track", s.params()),
            Self::Update {
                target,
                offline,
                allow_rewind,
            } => {
                let mut p = json!({"offline":offline,"allow_rewind":allow_rewind});
                match target {
                    UpdateTarget::Package(id) => p["id"] = json!(id),
                    UpdateTarget::All => p["all"] = json!(true),
                }
                ("packages.update", p)
            }
            Self::Pin(id) => ("packages.pin", json!({"id":id})),
            Self::Unpin(id) => ("packages.unpin", json!({"id":id})),
            Self::Rollback(id) => ("packages.rollback", json!({"id":id})),
            Self::Uninstall { id, purge } => ("packages.uninstall", json!({"id":id,"purge":purge})),
            Self::Expose { id, command, name } => {
                ("shims.expose", json!({"id":id,"command":command,"as":name}))
            }
            Self::Unexpose(name) => ("shims.unexpose", json!({"name":name})),
            Self::AddRepository(source) => {
                let mut p = json!(source);
                if source.github_asset_auth {
                    p["asset_auth"] = json!("gh");
                }
                ("repositories.add", p)
            }
            Self::RefreshRepository(alias) => ("repositories.refresh", json!({"alias":alias})),
            Self::RefreshAll => ("repositories.refresh", json!({"all":true})),
            Self::EnableRepository(alias) => ("repositories.enable", json!({"alias":alias})),
            Self::DisableRepository(alias) => ("repositories.disable", json!({"alias":alias})),
            Self::RenameRepository { alias, new_alias } => (
                "repositories.rename",
                json!({"alias":alias,"new_alias":new_alias}),
            ),
            Self::RemoveRepository(alias) => ("repositories.remove", json!({"alias":alias})),
            Self::CollectGarbage => ("system.gc", json!({})),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Trust,
    ConfirmPurge,
    AllowRewind,
    AllowYanked,
}
impl Approval {
    fn wire(self) -> &'static str {
        match self {
            Self::Trust => "trust",
            Self::ConfirmPurge => "confirm_purge",
            Self::AllowRewind => "allow_rewind",
            Self::AllowYanked => "allow_yanked",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct RevisionTarget {
    #[serde(rename = "uuid")]
    pub registry_id: Uuid,
    pub name: String,
    pub path: String,
    pub commit: String,
    pub tree: String,
    pub catalog_commit: String,
    pub version: String,
    pub source_ref: String,
    pub distribution: Distribution,
    pub artifact: Option<Artifact>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct BatchTarget {
    pub id: String,
    pub status: Option<String>,
    pub reason: Option<String>,
    pub error: Option<String>,
    pub plan: Option<PlanPreview>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct RollbackTarget {
    pub revision: String,
    pub version: String,
    pub commit: String,
}
#[derive(Clone, Debug, Deserialize, Default)]
pub struct Impact {
    pub deactivate: Option<String>,
    #[serde(default)]
    pub registered_shims: Vec<std::path::PathBuf>,
    #[serde(default)]
    pub purge_dirs: Vec<std::path::PathBuf>,
    pub path: Option<std::path::PathBuf>,
    #[serde(default)]
    pub items: Vec<CollectionEntry>,
    #[serde(default)]
    pub cache: Vec<CollectionEntry>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct CollectionEntry {
    pub key: Option<String>,
    pub revision: Option<String>,
    pub status: Option<String>,
    pub path: Option<std::path::PathBuf>,
    pub kind: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct SourceWork {
    pub status: String,
    pub last_refresh: Option<i64>,
    pub alias: String,
    pub mode: String,
    pub catalog_ref: String,
    pub catalog_commit: String,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct PlanPreview {
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub missing_dependencies: Vec<String>,
    pub dependency_check: Option<String>,
    #[serde(default)]
    pub source_work: Vec<SourceWork>,
    #[serde(rename = "_target")]
    pub target: Option<RevisionTarget>,
    #[serde(rename = "_batch", default)]
    pub packages: Vec<BatchTarget>,
    #[serde(rename = "_active")]
    pub expected_revision: Option<String>,
    #[serde(rename = "_rollback")]
    pub rollback: Option<RollbackTarget>,
    #[serde(rename = "_impact")]
    pub impact: Option<Impact>,
    pub uuid: Option<Uuid>,
    pub origin: Option<String>,
    pub catalog_commit: Option<String>,
}
#[derive(Clone, Debug)]
pub struct ChangePlan {
    pub plan_id: Uuid,
    pub change: Change,
    pub preview: PlanPreview,
    pub required_approvals: Vec<Approval>,
    /// Unix time in seconds.
    pub expires: i64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OperationState {
    Running,
    Succeeded,
    Partial,
    Failed,
    Cancelled,
}
#[derive(Clone, Debug, Deserialize)]
pub struct OperationError {
    pub code: String,
    pub message: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum ItemError {
    Domain(OperationError),
    Message(String),
}
#[derive(Clone, Debug, Deserialize)]
pub struct ItemResult {
    pub id: Option<String>,
    pub alias: Option<String>,
    pub status: Option<String>,
    pub error: Option<ItemError>,
    pub reason: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct ChangeResult {
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub partial_failure: bool,
    #[serde(default)]
    pub items: Vec<ItemResult>,
    pub id: Option<String>,
    pub revision: Option<String>,
    pub pinned: Option<bool>,
    pub purged: Option<bool>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Operation {
    pub operation_id: Uuid,
    pub status: OperationState,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub result: Option<ChangeResult>,
    pub error: Option<OperationError>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PageRequest {
    pub cursor: Option<String>,
    pub limit: Option<std::num::NonZeroUsize>,
    pub repo: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TrackingKind {
    Release,
    Fixed,
    Branch,
    Dev,
}
/// Distribution of the active payload. Development snapshots originate locally.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ActiveDistribution {
    Git,
    Artifact,
    Local,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActiveTracking {
    #[serde(default)]
    pub prerelease: bool,
    pub distribution: ActiveDistribution,
    pub kind: TrackingKind,
    #[serde(rename = "ref")]
    pub source_ref: String,
    pub selector: String,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Publication {
    Published,
    Unpublished,
    Stale,
    Disabled,
    Removed,
    Dev,
}
#[derive(Clone, Debug, Deserialize)]
pub struct BranchObservation {
    pub branch: String,
    pub commit: Option<String>,
    pub checked_at: Option<i64>,
    pub status: String,
}
#[derive(Clone, Debug, Deserialize)]
pub struct CachedCandidate {
    pub commit: String,
    pub tree: String,
    pub version: String,
    pub update_available: Option<bool>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct InstalledPackage {
    pub publication: Publication,
    pub source: Option<RepositoryInfo>,
    pub releases: Vec<Release>,
    pub known_releases: Vec<Release>,
    pub last_observation: Option<BranchObservation>,
    pub id: String,
    pub registry_id: Uuid,
    pub declared_version: String,
    pub active_revision: String,
    pub tracking: ActiveTracking,
    pub pinned: bool,
    pub missing_dependencies: Vec<String>,
    pub manifest: Manifest,
    pub commit: String,
    pub tree: String,
    pub digest: String,
    pub raw_tag: Option<String>,
    pub artifact: Option<Artifact>,
    pub readme: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct CatalogPackage {
    pub id: String,
    pub registry_id: Uuid,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub tracking: PublishedTracking,
    pub releases: Vec<Release>,
    pub manifest: Option<Manifest>,
    pub readme: Option<String>,
}
#[derive(Clone, Debug)]
pub enum PackageInfo {
    Installed(Box<InstalledPackage>),
    Available(Box<CatalogPackage>),
}
#[derive(Clone, Debug, Deserialize)]
pub struct RepositoryInfo {
    pub error: Option<String>,
    pub last_refresh: Option<i64>,
    pub uuid: Uuid,
    pub alias: String,
    pub url: String,
    pub auth: Authentication,
    pub catalog_ref: String,
    pub catalog_commit: String,
    pub enabled: bool,
    pub stale: bool,
    pub removed: bool,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    Pinned,
    Dev,
    Available,
    UpToDate,
    Stale,
    Unknown,
    Blocked,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Update {
    pub publication: Publication,
    pub source: Option<RepositoryInfo>,
    pub last_observation: Option<BranchObservation>,
    pub cached_candidate: Option<CachedCandidate>,
    #[serde(default)]
    pub missing_dependencies: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub id: String,
    pub status: UpdateStatus,
    pub update_available: Option<bool>,
    pub commit: Option<String>,
    pub tree: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
}

impl Context {
    pub fn plan_change(&self, change: Change) -> Result<ChangePlan> {
        #[derive(Deserialize)]
        struct Reviewed {
            plan_id: Uuid,
            params: PlanPreview,
            required_approvals: Vec<Approval>,
            expires: i64,
        }
        let (action, params) = change.wire();
        let reviewed: Reviewed = serde_json::from_value(self.plan(action, &params)?)?;
        Ok(ChangePlan {
            plan_id: reviewed.plan_id,
            change,
            preview: reviewed.params,
            required_approvals: reviewed.required_approvals,
            expires: reviewed.expires,
        })
    }

    /// Applies the reviewed plan synchronously and returns its durable operation ID.
    pub fn apply_plan(&self, plan: &ChangePlan, approvals: &[Approval]) -> Result<Operation> {
        let explicit = approvals
            .iter()
            .map(|a| a.wire().to_owned())
            .collect::<Vec<_>>();
        Ok(serde_json::from_value(
            self.apply(&plan.plan_id.to_string(), &explicit)?,
        )?)
    }
    pub fn operation_status(&self, id: Uuid) -> Result<Operation> {
        Ok(serde_json::from_value(self.query(
            "operations.status",
            &json!({"operation_id":id}),
        )?)?)
    }
    pub fn cancel_operation(&self, id: Uuid) -> Result<Operation> {
        Ok(serde_json::from_value(self.query(
            "operations.cancel",
            &json!({"operation_id":id}),
        )?)?)
    }
    pub fn installed_packages(&self, page: &PageRequest) -> Result<Page<InstalledPackage>> {
        Ok(serde_json::from_value(
            self.query("packages.list", &json!(page))?,
        )?)
    }
    pub fn search_packages(&self, query: &str, page: &PageRequest) -> Result<Page<CatalogPackage>> {
        let mut p = json!(page);
        p["query"] = json!(query);
        Ok(serde_json::from_value(self.query("packages.search", &p)?)?)
    }
    pub fn package_info(&self, id: &str) -> Result<PackageInfo> {
        let v = self.query("packages.info", &json!({"id":id}))?;
        if v["installed"] == true {
            Ok(PackageInfo::Installed(Box::new(serde_json::from_value(v)?)))
        } else {
            Ok(PackageInfo::Available(Box::new(serde_json::from_value(v)?)))
        }
    }
    pub fn repositories(&self, page: &PageRequest) -> Result<Page<RepositoryInfo>> {
        Ok(serde_json::from_value(
            self.query("repositories.list", &json!(page))?,
        )?)
    }
    pub fn available_updates(&self) -> Result<Vec<Update>> {
        let mut updates = Vec::new();
        let mut request = PageRequest::default();
        loop {
            let result: Page<Update> =
                serde_json::from_value(self.query("updates.list", &json!(request))?)?;
            updates.extend(result.items);
            request.cursor = result.next_cursor;
            if request.cursor.is_none() {
                return Ok(updates);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_selection_sends_no_release_flags() {
        let action = Change::Install(Selection::new(
            "team/demo",
            Tracking::Branch("topic".into()),
        ));
        let (name, p) = action.wire();
        assert_eq!(name, "packages.install");
        assert_eq!(p["id"], "team/demo");
        assert_eq!(p["branch"], "topic");
        assert!(
            p.get("release").is_none()
                && p.get("version").is_none()
                && p.get("distribution").is_none()
        );
    }
    #[test]
    fn typed_client_reviews_trust_and_installs_a_frozen_branch() -> Result<()> {
        use std::{fs, process::Command};
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let k = Context {
            db: rusqlite::Connection::open_in_memory()?,
            data: root.join("data"),
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
            bin: root.join("bin"),
        };
        for dir in [
            &k.data,
            &k.config,
            &k.state,
            &k.cache,
            &k.data.join("staging"),
        ] {
            crate::private_dir(dir)?;
        }
        crate::transactions::init(&k.db)?;
        crate::engine::init(&k.db)?;
        crate::registry::init(&k.db)?;
        let repo = root.join("repo");
        k.query("dev.repo.init", &json!({"path":repo}))?;
        k.query(
            "dev.init",
            &json!({"name":"demo","path":repo.join("packages/demo")}),
        )?;
        fs::write(
            repo.join("index/demo.toml"),
            r#"schema=1
[package]
name="demo"
path="packages/demo"
description="Test package"
[tracking]
default="branch"
default_branch="main"
branches=["main"]
"#,
        )?;
        for args in [
            vec!["init", "-qb", "main"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            let status = Command::new("git")
                .current_dir(&repo)
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()?;
            assert!(status.success());
        }
        let change = Change::AddRepository(RepositorySource {
            alias: "local".into(),
            url: repo.to_str().unwrap().into(),
            auth: Authentication::Local,
            catalog_branch: None,
            expected_account: None,
            github_asset_auth: false,
        });
        let plan = k.plan_change(change)?;
        assert_eq!(plan.required_approvals, vec![Approval::Trust]);
        assert!(plan.preview.uuid.is_some() && plan.preview.origin.is_some());
        assert_eq!(
            crate::error_code(&k.apply_plan(&plan, &[]).unwrap_err()),
            "TRUST_REQUIRED"
        );
        k.apply_plan(&plan, &[Approval::Trust])?;
        let page = PageRequest::default();
        assert_eq!(k.repositories(&page)?.items[0].alias, "local");
        assert_eq!(k.search_packages("demo", &page)?.items[0].id, "local/demo");
        assert!(matches!(k.package_info("demo")?, PackageInfo::Available(_)));
        let install = k.plan_change(Change::Install(Selection::new(
            "demo",
            Tracking::Branch("main".into()),
        )))?;
        let target = install.preview.target.as_ref().unwrap();
        let op = k.apply_plan(&install, &[])?;
        assert_eq!(
            k.operation_status(op.operation_id)?.status,
            OperationState::Succeeded
        );
        let installed = k.installed_packages(&page)?;
        assert_eq!(installed.items[0].commit, target.commit);
        assert_eq!(installed.items[0].manifest.package.name, "demo");
        assert!(matches!(k.package_info("demo")?, PackageInfo::Installed(_)));
        assert_eq!(k.available_updates()?[0].status, UpdateStatus::UpToDate);
        let pin = k.plan_change(Change::Pin("demo".into()))?;
        assert_eq!(
            pin.preview.expected_revision.as_deref(),
            Some(installed.items[0].active_revision.as_str())
        );
        assert_eq!(k.apply_plan(&pin, &[])?.result.unwrap().pinned, Some(true));
        Ok(())
    }
}

#[cfg(test)]
mod tracking_dto_tests {
    use super::*;
    #[test]
    fn tracking_preserves_the_distribution_including_local_development() {
        for (kind, dist) in [("release", "artifact"), ("branch", "git"), ("dev", "local")] {
            let input = json!({"kind":kind,"ref":"main","selector":"main","distribution":dist,"prerelease":false});
            let decoded: ActiveTracking = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(json!(decoded), input);
        }
    }
}
