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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_selection_sends_no_release_flags() {
        let action=Change::Install(Selection::new("team/demo",Tracking::Branch("topic".into())));
        let (name,p)=action.wire();
        assert_eq!(name,"packages.install");
        assert_eq!(p["id"],"team/demo");
        assert_eq!(p["branch"],"topic");
        assert!(p.get("release").is_none() && p.get("version").is_none() && p.get("distribution").is_none());
    }
}
