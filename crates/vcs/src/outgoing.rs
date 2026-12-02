//! What a push would send: the target remote and branch, the commits it doesn't have yet,
//! and the files they touch (for the Push dialog).

use anyhow::{Result, bail};

use super::history::parse_name_status;
use super::{Commit, CommitFile, GitProgress, PushSummary, Repo};

/// Hash of the empty tree: the base to diff a root commit against.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbabb8a7";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushTarget {
    pub remote: String,
    /// The remote's push URL, to tell remotes apart.
    pub url: Option<String>,
    pub branch: String,
    /// The remote has no such branch yet.
    pub new_branch: bool,
}

impl PushTarget {
    /// e.g. `origin/main`.
    pub fn name(&self) -> String {
        format!("{}/{}", self.remote, self.branch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub local: String,
    /// `None` when the repository has no remote to push to.
    pub target: Option<PushTarget>,
    /// Newest first.
    pub commits: Vec<Commit>,
    /// Everything the commits change, taken together.
    pub files: Vec<CommitFile>,
    /// The `git diff` range `files` was listed from, to show one file's combined change.
    pub range: Option<String>,
    /// Commits on the target the local branch lacks: the push would be rejected.
    pub behind: u32,
    /// Every remote, to push somewhere else.
    pub remotes: Vec<String>,
}

impl Repo {
    /// What pushing the local branch `branch` would send to its upstream (or the
    /// same-named branch on the default remote).
    pub fn outgoing(&self, branch: &str) -> Result<Outgoing> {
        let target = self.push_target(branch)?;
        self.outgoing_with(branch, target)
    }

    /// What pushing `branch` to `remote_branch` on `remote` would send.
    pub fn outgoing_to(&self, branch: &str, remote: &str, remote_branch: &str) -> Result<Outgoing> {
        let target = self.target(remote, remote_branch);
        self.outgoing_with(branch, Some(target))
    }

    fn outgoing_with(&self, branch: &str, target: Option<PushTarget>) -> Result<Outgoing> {
        let remotes = self.remotes()?;
        let Some(target) = target else {
            return Ok(Outgoing {
                local: branch.into(),
                target: None,
                commits: self.commits(&[branch])?,
                files: Vec::new(),
                range: None,
                behind: 0,
                remotes,
            });
        };
        let remote_ref = format!("refs/remotes/{}", target.name());
        let (commits, range, behind) = if target.new_branch {
            let commits = self.commits(&[branch, "--not", "--remotes"])?;
            let range = commits
                .last()
                .map(|oldest| format!("{}..{branch}", self.parent_or_empty(&oldest.hash)));
            (commits, range, 0)
        } else {
            let behind = self
                .run(&["rev-list", "--count", &format!("{branch}..{remote_ref}")])?
                .trim()
                .parse()
                .unwrap_or(0);
            let commits = self.commits(&[&format!("{remote_ref}..{branch}")])?;
            (commits, Some(format!("{remote_ref}...{branch}")), behind)
        };
        let files = match &range {
            Some(range) => parse_name_status(&self.run(&["diff", "--name-status", "-M", range])?),
            None => Vec::new(),
        };
        Ok(Outgoing {
            local: branch.into(),
            target: Some(target),
            commits,
            files,
            range,
            behind,
            remotes,
        })
    }

    /// Patch of `file` over the whole outgoing `range` (all commits together).
    pub fn range_file_diff(&self, range: &str, file: &CommitFile) -> Result<String> {
        let mut args = vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "-M",
            range,
            "--",
            &file.path,
        ];
        // A rename is only detected when both of its paths are in the pathspec.
        args.extend(file.orig_path.as_deref());
        self.run(&args)
    }

    /// Pushes `local` to `target`; a branch without an upstream gets this one. `force`
    /// overwrites the remote branch, but only if it is still where we last fetched it.
    pub fn push_to(&self, local: &str, target: &PushTarget, tags: bool, force: bool) -> Result<PushSummary> {
        self.push_to_with_progress(local, target, tags, force, &|_| {})
    }

    /// [`Self::push_to`], reporting hook output and transfer progress as it happens.
    pub fn push_to_with_progress(
        &self,
        local: &str,
        target: &PushTarget,
        tags: bool,
        force: bool,
        progress: &dyn Fn(GitProgress),
    ) -> Result<PushSummary> {
        let commits = self
            .outgoing_to(local, &target.remote, &target.branch)?
            .commits
            .len() as u32;
        if commits == 0 && !target.new_branch && !tags && !force {
            return Ok(PushSummary::UpToDate);
        }
        let refspec = format!("refs/heads/{local}:refs/heads/{}", target.branch);
        // Without a terminal git stays silent unless asked for progress.
        let mut args = vec!["push", "--progress"];
        if self.branch_config(local, "remote").is_none() {
            args.push("--set-upstream");
        }
        if tags {
            args.push("--tags");
        }
        if force {
            args.push("--force-with-lease");
        }
        args.extend([target.remote.as_str(), refspec.as_str()]);
        self.run_with_progress(&args, progress)?;
        Ok(PushSummary::Pushed {
            commits,
            upstream: target.name(),
            new_branch: target.new_branch,
        })
    }

    /// The configured upstream, else the same-named branch on the default remote.
    fn push_target(&self, branch: &str) -> Result<Option<PushTarget>> {
        if !self.has_ref(&format!("refs/heads/{branch}")) {
            bail!("{branch} is not a local branch");
        }
        let upstream = self
            .branch_config(branch, "remote")
            .filter(|remote| remote != ".")
            .zip(
                self.branch_config(branch, "merge")
                    .and_then(|m| m.strip_prefix("refs/heads/").map(str::to_string)),
            );
        let (remote, remote_branch) = if let Some(upstream) = upstream {
            upstream
        } else {
            let remotes = self.remotes()?;
            let remote = remotes
                .iter()
                .find(|r| *r == "origin")
                .or(remotes.first())
                .cloned();
            let Some(remote) = remote else {
                return Ok(None);
            };
            (remote, branch.to_string())
        };
        Ok(Some(self.target(&remote, &remote_branch)))
    }

    fn target(&self, remote: &str, branch: &str) -> PushTarget {
        let url = self
            .run(&["remote", "get-url", "--push", remote])
            .ok()
            .map(|s| s.trim().to_string());
        PushTarget {
            remote: remote.into(),
            url,
            branch: branch.into(),
            new_branch: !self.has_ref(&format!("refs/remotes/{remote}/{branch}")),
        }
    }

    /// `branch.<name>.<key>` from the git config.
    fn branch_config(&self, branch: &str, key: &str) -> Option<String> {
        self.run(&["config", "--get", &format!("branch.{branch}.{key}")])
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn has_ref(&self, name: &str) -> bool {
        self.run(&["rev-parse", "--verify", "--quiet", name]).is_ok()
    }

    fn parent_or_empty(&self, hash: &str) -> String {
        let parent = format!("{hash}^");
        if self.has_ref(&parent) {
            parent
        } else {
            EMPTY_TREE.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::remote_and_clone;

    fn subjects(outgoing: &Outgoing) -> Vec<&str> {
        outgoing.commits.iter().map(|c| c.subject.as_str()).collect()
    }

    fn paths(outgoing: &Outgoing) -> Vec<&str> {
        outgoing.files.iter().map(|f| f.path.as_str()).collect()
    }

    #[test]
    fn lists_commits_and_files_for_the_upstream() {
        let (remote, local) = remote_and_clone();
        let outgoing = local.0.outgoing("main").unwrap();
        assert!(outgoing.commits.is_empty() && outgoing.files.is_empty());
        let target = outgoing.target.unwrap();
        assert_eq!((target.name(), target.new_branch), ("origin/main".into(), false));
        assert_eq!(target.url.as_deref(), Some(remote.0.root.to_str().unwrap()));

        local.commit_file("a.txt", "1\n2\n", "second");
        local.commit_file("dir/b.txt", "b\n", "third");
        let outgoing = local.0.outgoing("main").unwrap();
        assert_eq!(subjects(&outgoing), ["third", "second"]);
        assert_eq!(paths(&outgoing), ["a.txt", "dir/b.txt"]);
        assert_eq!(outgoing.behind, 0);

        let range = outgoing.range.as_deref().unwrap();
        let patch = local.0.range_file_diff(range, &outgoing.files[0]).unwrap();
        assert!(patch.contains("+++ b/a.txt") && patch.contains("+2"), "{patch}");

        remote.commit_file("c.txt", "c\n", "from remote");
        local.git(&["fetch", "-q"]);
        assert_eq!(local.0.outgoing("main").unwrap().behind, 1);
    }

    #[test]
    fn pushes_a_new_branch_and_tracks_it() {
        let (remote, local) = remote_and_clone();
        local.git(&["checkout", "-q", "-b", "feature"]);
        local.commit_file("d.txt", "d\n", "feature work");
        let outgoing = local.0.outgoing("feature").unwrap();
        let target = outgoing.target.clone().unwrap();
        assert_eq!(
            (target.name(), target.new_branch),
            ("origin/feature".into(), true)
        );
        assert_eq!(
            (subjects(&outgoing), paths(&outgoing)),
            (vec!["feature work"], vec!["d.txt"])
        );
        let patch = local
            .0
            .range_file_diff(outgoing.range.as_deref().unwrap(), &outgoing.files[0])
            .unwrap();
        assert!(patch.contains("+d"), "{patch}");

        assert_eq!(
            local.0.push_to("feature", &target, false, false).unwrap(),
            PushSummary::Pushed {
                commits: 1,
                upstream: "origin/feature".into(),
                new_branch: true
            }
        );
        assert!(remote.git(&["branch", "--list", "feature"]).contains("feature"));
        let after = local.0.outgoing("feature").unwrap();
        let target = after.target.unwrap();
        assert!(after.commits.is_empty() && !target.new_branch);
        assert_eq!(
            local.0.push_to("feature", &target, false, false).unwrap(),
            PushSummary::UpToDate
        );
    }

    #[test]
    fn pushes_to_another_branch_and_forces_a_rewritten_one() {
        let (remote, local) = remote_and_clone();
        local.commit_file("a.txt", "2\n", "second");
        let other = local.0.outgoing_to("main", "origin", "review").unwrap();
        let target = other.target.clone().unwrap();
        assert!(target.new_branch);
        assert_eq!(subjects(&other), ["second"]);
        local.0.push_to("main", &target, false, false).unwrap();
        assert!(remote.git(&["branch", "--list", "review"]).contains("review"));
        // main already tracked origin/main: pushing elsewhere doesn't change that.
        assert_eq!(local.0.outgoing("main").unwrap().target.unwrap().branch, "main");

        let main = local.0.outgoing("main").unwrap().target.unwrap();
        local.0.push_to("main", &main, false, false).unwrap();
        local.git(&["commit", "-q", "--amend", "-m", "second, reworded"]);
        assert_eq!(local.0.outgoing("main").unwrap().behind, 1);
        assert!(local.0.push_to("main", &main, false, false).is_err());
        local.0.push_to("main", &main, false, true).unwrap();
        assert_eq!(
            remote.git(&["log", "-1", "--format=%s", "main"]).trim(),
            "second, reworded"
        );
    }

    #[test]
    fn without_a_remote_there_is_no_target() {
        let (_remote, local) = remote_and_clone();
        local.git(&["remote", "remove", "origin"]);
        let outgoing = local.0.outgoing("main").unwrap();
        assert_eq!(outgoing.target, None);
        assert_eq!(subjects(&outgoing), ["first"]);
    }
}
