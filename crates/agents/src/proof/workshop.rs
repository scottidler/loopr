//! The place where one reviewer works on both versions of the code. The built
//! checkouts lie below its own changes, so the proofs never see those.

use std::time::Duration;

use tools::jail::{Jail, JailRun, ReviewedCheckout};

use super::folder::Folder;
use super::{Checkouts, Version};

/// Its folder goes away when it is dropped.
#[derive(Debug)]
pub struct Workshop<'a> {
    checkouts: &'a Checkouts,
    folder: Folder,
}

impl Checkouts {
    /// A new place without any changes.
    pub fn workshop(&self) -> std::io::Result<Workshop<'_>> {
        Ok(Workshop {
            checkouts: self,
            folder: self.folder.below("workshop")?,
        })
    }
}

impl Workshop<'_> {
    /// Run a bash command on `version`. Needs `&mut`, because two commands at the
    /// same time would share the layer with the changes.
    pub async fn run(&mut self, version: Version, command: &str, limit: Duration) -> std::io::Result<JailRun> {
        let (old, new) = (self.checkouts.source(Version::Old), self.checkouts.source(Version::New));
        let (old_changes, new_changes) = (self.folder.path().join("old"), self.folder.path().join("new"));
        let old = old.is_dir().then_some(ReviewedCheckout {
            checkout: &old,
            changes: &old_changes,
        });
        let new = ReviewedCheckout {
            checkout: &new,
            changes: &new_changes,
        };
        let (chosen, other) = match version {
            Version::New => (new, old),
            Version::Old => {
                let old =
                    old.ok_or_else(|| std::io::Error::other("there is no old code: its commit is not recorded"))?;
                (old, Some(new))
            }
        };
        let scratch = self.folder.path().join("scratch");
        let jail = Jail::to_review(chosen, other, &scratch, &self.checkouts.packages)?;
        jail.run(command, &[], limit).await
    }
}

#[cfg(test)]
mod tests;
