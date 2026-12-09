//! The history graph's single-level menu. A commit's actions and those of its
//! primary branch share one list in fixed blocks, as in GitKraken, so the
//! frequent ones take one click and keep their place between menus. Only the
//! reset modes and the rarely used actions fold into inline groups.
use super::*;

/// The menu's blocks, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Block {
    /// Actions on the multi-selection, shown only while one exists.
    Selection,
    /// Browsing the commit's files leads: Enter on a freshly opened menu runs
    /// the first row, and this one changes nothing.
    Browse,
    Sync,
    Integrate,
    Checkout,
    Rewrite,
    /// Folded: soft, mixed and hard reset to the commit.
    Reset,
    Branch,
    Copy,
    Compare,
    View,
    /// Folded: the rarely used actions; see [`block`].
    More,
}

/// One operation that both the commit and its primary branch offer.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Duplicate {
    CreateBranch,
    CreateTag,
    Merge,
    Rebase,
    MarkForComparison,
    CompareWithWorkingTree,
    CompareWithMarked,
    CompareWithMergeBase,
    NewWorktree,
    CopyBranchName(String),
}

impl Duplicate {
    /// The branch's entry names the branch where the commit's names a SHA, or
    /// checks the branch itself out; the commit's carries the shortcut and
    /// the commit-wide label otherwise.
    fn branch_wins(&self) -> bool {
        matches!(
            self,
            Self::Merge | Self::Rebase | Self::MarkForComparison | Self::NewWorktree
        )
    }

    /// Whether both entries run the same operation. The branch's merge runs
    /// at once, while the commit's asks first and is disabled once the commit
    /// is merged, so the merge key keeps the commit's action.
    fn same_operation(&self) -> bool {
        !matches!(self, Self::Merge)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Branch,
    Commit,
}

struct Candidate {
    source: Source,
    index: usize,
    block: Block,
    /// Order inside the block; equal ranks keep their source order.
    rank: u8,
    duplicate: Option<Duplicate>,
    /// A shortcut taken over from the duplicate this entry replaced.
    inherited_shortcut: Option<SharedString>,
}

/// Compose `commit` (the commit menu, header included) and `branch` (the
/// primary branch's actions) into the graph's single-level menu, without its
/// header. Every entry of both sources keeps its action, tooltip and labels;
/// an operation both offer appears once.
pub(super) fn model(
    expanded: Option<HistoryActionGroup>,
    commit: &ContextMenuModel,
    branch: Option<&ContextMenuModel>,
    commit_id: &CommitId,
    current_branch: &str,
    language: Language,
) -> ContextMenuModel {
    let mut candidates = Vec::new();
    for (source, model) in branch
        .map(|model| (Source::Branch, model))
        .into_iter()
        .chain([(Source::Commit, commit)])
    {
        for (index, item) in model.items.iter().enumerate() {
            if let ContextMenuItem::Entry { action, .. } = item {
                candidates.push(Candidate {
                    source,
                    index,
                    block: block(action, commit_id),
                    rank: rank(action, source),
                    duplicate: duplicate(action),
                    inherited_shortcut: None,
                });
            }
        }
    }
    let kept_shortcuts = drop_duplicates(&mut candidates, commit, branch);
    candidates.sort_by_key(|candidate| (candidate.block, candidate.rank));

    let source_model = |source| match source {
        Source::Branch => branch.unwrap_or(commit),
        Source::Commit => commit,
    };
    let mut result = ContextMenuModel::new(Vec::new());
    result.shortcut_actions = kept_shortcuts;
    let mut previous_block = None;
    let mut ix = 0;
    while ix < candidates.len() {
        let block = candidates[ix].block;
        let end = candidates[ix..]
            .iter()
            .position(|candidate| candidate.block != block)
            .map_or(candidates.len(), |len| ix + len);
        if previous_block.is_some() {
            result.items.push(ContextMenuItem::Separator);
        }
        previous_block = Some(block);
        let folded = match block {
            Block::Reset => Some((
                HistoryActionGroup::Reset,
                "reset",
                match language {
                    Language::English => format!("Reset {current_branch} to this commit"),
                    Language::TraditionalChinese => format!("重設 {current_branch} 至此提交"),
                },
            )),
            Block::More => Some((
                HistoryActionGroup::More,
                "more",
                language.text("More", "其他").to_owned(),
            )),
            _ => None,
        };
        let Some((group, key, label)) = folded else {
            for candidate in &candidates[ix..end] {
                append(&mut result, source_model(candidate.source), candidate, 0);
            }
            ix = end;
            continue;
        };
        let expanded = expanded == Some(group);
        let start = result.items.len();
        result
            .entry_debug_selectors
            .insert(start, format!("context_menu_graph_group_{key}").into());
        result.items.push(ContextMenuItem::Entry {
            label: label.into(),
            icon: Some(
                if expanded {
                    "icons/chevron_down.svg"
                } else {
                    "icons/chevron_right.svg"
                }
                .into(),
            ),
            shortcut: None,
            disabled: false,
            action: Box::new(ContextMenuAction::ToggleHistoryActionGroup {
                target: None,
                group,
            }),
        });
        for candidate in &candidates[ix..end] {
            // Shortcuts reach folded entries without expanding them.
            push_shortcut(&mut result, source_model(candidate.source), candidate);
            if expanded {
                append(&mut result, source_model(candidate.source), candidate, 1);
            }
        }
        result.groups.push(start..result.items.len());
        ix = end;
    }
    result
}

/// Keep one entry per operation both sources offer, so every key keeps its
/// action. A kept entry that runs the same operation takes over the dropped
/// one's shortcut; otherwise the key keeps running the dropped entry's action
/// without a row, which is returned for the menu's shortcut table.
fn drop_duplicates(
    candidates: &mut Vec<Candidate>,
    commit: &ContextMenuModel,
    branch: Option<&ContextMenuModel>,
) -> Vec<(SharedString, bool, ContextMenuAction)> {
    let shortcut = |candidate: &Candidate| {
        let model = match candidate.source {
            Source::Branch => branch.unwrap_or(commit),
            Source::Commit => commit,
        };
        match model.items.get(candidate.index) {
            Some(ContextMenuItem::Entry { shortcut, .. }) => shortcut.clone(),
            _ => None,
        }
    };
    let mut dropped = vec![false; candidates.len()];
    let mut kept_shortcuts = Vec::new();
    for loser in 0..candidates.len() {
        let Some(duplicate) = candidates[loser].duplicate.clone() else {
            continue;
        };
        let loser_source = candidates[loser].source;
        let winner_source = if duplicate.branch_wins() {
            Source::Branch
        } else {
            Source::Commit
        };
        if loser_source == winner_source {
            continue;
        }
        let Some(winner) = candidates.iter().position(|candidate| {
            candidate.source == winner_source && candidate.duplicate.as_ref() == Some(&duplicate)
        }) else {
            continue;
        };
        dropped[loser] = true;
        let Some(loser_shortcut) = shortcut(&candidates[loser]) else {
            continue;
        };
        if !duplicate.same_operation() {
            let model = match loser_source {
                Source::Branch => branch.unwrap_or(commit),
                Source::Commit => commit,
            };
            if let Some(ContextMenuItem::Entry {
                disabled, action, ..
            }) = model.items.get(candidates[loser].index)
            {
                kept_shortcuts.push((loser_shortcut, *disabled, action.as_ref().clone()));
            }
        } else if shortcut(&candidates[winner]).is_none()
            && candidates[winner].inherited_shortcut.is_none()
        {
            candidates[winner].inherited_shortcut = Some(loser_shortcut);
        }
    }
    let mut ix = 0;
    candidates.retain(|_| {
        let keep = !dropped[ix];
        ix += 1;
        keep
    });
    kept_shortcuts
}

fn append(
    result: &mut ContextMenuModel,
    source: &ContextMenuModel,
    candidate: &Candidate,
    depth: u8,
) {
    let new = result.items.len();
    let mut item = source.items[candidate.index].clone();
    if let ContextMenuItem::Entry { shortcut, .. } = &mut item
        && shortcut.is_none()
    {
        shortcut.clone_from(&candidate.inherited_shortcut);
    }
    if depth > 0 {
        result.entry_depths.insert(new, depth);
    }
    for (from, to) in [
        (&source.entry_tooltips, &mut result.entry_tooltips),
        (
            &source.entry_debug_selectors,
            &mut result.entry_debug_selectors,
        ),
        (&source.entry_source_labels, &mut result.entry_source_labels),
    ] {
        if let Some(value) = from.get(&candidate.index) {
            to.insert(new, value.clone());
        }
    }
    if depth == 0 {
        push_shortcut(result, source, candidate);
    }
    result.items.push(item);
}

fn push_shortcut(result: &mut ContextMenuModel, source: &ContextMenuModel, candidate: &Candidate) {
    if let Some(ContextMenuItem::Entry {
        shortcut,
        disabled,
        action,
        ..
    }) = source.items.get(candidate.index)
        && let Some(shortcut) = shortcut.clone().or(candidate.inherited_shortcut.clone())
    {
        result
            .shortcut_actions
            .push((shortcut, *disabled, action.as_ref().clone()));
    }
}

/// The branch's entries lead a block (its merge before the commit's
/// interactive rebase); the copies read SHA, then branch names, then the rest.
fn rank(action: &ContextMenuAction, source: Source) -> u8 {
    match action {
        ContextMenuAction::CopyCommitSha { .. } => 0,
        ContextMenuAction::CopyBranchName { .. } => 1,
        ContextMenuAction::CopyCommitTitles { .. }
        | ContextMenuAction::CopyText { .. }
        | ContextMenuAction::ExportPatch { .. } => 2,
        _ if source == Source::Branch => 0,
        _ => 1,
    }
}

fn duplicate(action: &ContextMenuAction) -> Option<Duplicate> {
    Some(match action {
        ContextMenuAction::MergeRef { .. } => Duplicate::Merge,
        ContextMenuAction::MarkForComparison { .. } => Duplicate::MarkForComparison,
        ContextMenuAction::CompareWithWorkingTree { .. } => Duplicate::CompareWithWorkingTree,
        ContextMenuAction::CompareWithMarked { .. } => Duplicate::CompareWithMarked,
        ContextMenuAction::CompareWithMergeBase { .. } => Duplicate::CompareWithMergeBase,
        ContextMenuAction::OpenWorktreeAddPrompt { .. } => Duplicate::NewWorktree,
        ContextMenuAction::CopyBranchName { text } => Duplicate::CopyBranchName(text.clone()),
        ContextMenuAction::OpenPopover { kind } => match kind {
            PopoverKind::CreateBranchFromRefPrompt { .. } => Duplicate::CreateBranch,
            PopoverKind::CreateTagPrompt { .. } => Duplicate::CreateTag,
            PopoverKind::MergeCommitConfirm { .. } => Duplicate::Merge,
            PopoverKind::RebaseOntoConfirm { .. } => Duplicate::Rebase,
            _ => return None,
        },
        _ => return None,
    })
}

fn block(action: &ContextMenuAction, commit_id: &CommitId) -> Block {
    match action {
        ContextMenuAction::SquashSelectedCommits { .. }
        | ContextMenuAction::OpenInteractiveCherryPickSetup { .. } => Block::Selection,
        ContextMenuAction::CopyCommitTitles { commit_ids, .. } if commit_ids.len() > 1 => {
            Block::Selection
        }
        ContextMenuAction::Push { .. }
        | ContextMenuAction::PushBranch { .. }
        | ContextMenuAction::PushWithTags { .. }
        | ContextMenuAction::PushTag { .. }
        | ContextMenuAction::Pull { .. }
        | ContextMenuAction::PullBranch { .. }
        | ContextMenuAction::FetchRemote { .. }
        | ContextMenuAction::SetUpstreamBranch { .. }
        | ContextMenuAction::UnsetUpstreamBranch { .. } => Block::Sync,
        ContextMenuAction::MergeRef { .. }
        | ContextMenuAction::LoadInteractiveRebaseSetup { .. } => Block::Integrate,
        ContextMenuAction::CheckoutBranch { .. }
        | ContextMenuAction::CheckoutCommit { .. }
        | ContextMenuAction::OpenRepo { .. }
        | ContextMenuAction::OpenWorktreeAddPrompt { .. } => Block::Checkout,
        ContextMenuAction::CherryPickCommit { .. }
        | ContextMenuAction::RevertCommit { .. }
        | ContextMenuAction::EditCommitMessage { .. } => Block::Rewrite,
        ContextMenuAction::DeleteBranch { .. } => Block::Branch,
        ContextMenuAction::CopyBranchName { .. } | ContextMenuAction::CopyCommitSha { .. } => {
            Block::Copy
        }
        ContextMenuAction::MarkForComparison { .. }
        | ContextMenuAction::CompareWithMarked { .. }
        | ContextMenuAction::CompareWithMergeBase { .. }
        | ContextMenuAction::CompareWithWorkingTree { .. } => Block::Compare,
        ContextMenuAction::BrowseRepositoryAtCommit { .. } => Block::Browse,
        ContextMenuAction::ToggleBranchPin { .. } => Block::View,
        ContextMenuAction::OpenPopover { kind } => match kind {
            PopoverKind::PushSetUpstreamPrompt { .. } | PopoverKind::ForcePushConfirm { .. } => {
                Block::Sync
            }
            PopoverKind::RebaseOntoConfirm { .. } | PopoverKind::MergeCommitConfirm { .. } => {
                Block::Integrate
            }
            PopoverKind::CheckoutRemoteBranchPrompt { .. } => Block::Checkout,
            PopoverKind::CreateBranchFromRefPrompt { .. } => Block::Rewrite,
            // Undo commit resets to the parent and stays in view; the reset
            // modes for this commit fold together.
            PopoverKind::ResetPrompt { target, .. } if target != commit_id.as_ref() => {
                Block::Rewrite
            }
            PopoverKind::ResetPrompt { .. } => Block::Reset,
            PopoverKind::RenameBranchPrompt { .. }
            | PopoverKind::BranchDeleteConfirm { .. }
            | PopoverKind::ForceDeleteBranchConfirm(_)
            | PopoverKind::BranchWorktreeCleanupConfirm { .. }
            | PopoverKind::Repo {
                kind: RepoPopoverKind::Remote(RemotePopoverKind::DeleteBranchConfirm { .. }),
                ..
            } => Block::Branch,
            PopoverKind::CreateTagPrompt { .. } => Block::View,
            _ => Block::More,
        },
        // Kept off the first level so the menu fits a laptop screen: squash,
        // a single commit's title, permalink and patch, focus, fixup, bisect,
        // fetch and prune, extension items, and any action added later. They
        // are kept, never dropped.
        _ => Block::More,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tip() -> CommitId {
        CommitId("aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa".into())
    }

    fn entry(label: &str, shortcut: Option<&str>, action: ContextMenuAction) -> ContextMenuItem {
        ContextMenuItem::Entry {
            label: label.to_owned().into(),
            icon: None,
            shortcut: shortcut.map(|key| key.to_owned().into()),
            disabled: false,
            action: Box::new(action),
        }
    }

    fn popover(kind: PopoverKind) -> ContextMenuAction {
        ContextMenuAction::OpenPopover { kind }
    }

    /// A branch tip's two sources, as `commit::model` and `branch::model`
    /// build them, reduced to the entries whose placement matters.
    fn branch_tip_sources() -> (ContextMenuModel, ContextMenuModel) {
        let repo_id = RepoId(1);
        let sha = tip();
        let create_branch = |target: &str| {
            popover(PopoverKind::CreateBranchFromRefPrompt {
                repo_id,
                target: target.into(),
                source_selectable: false,
                name_prefix: String::new(),
                checkout_on_open: true,
            })
        };
        let rebase = |onto: &str| {
            popover(PopoverKind::RebaseOntoConfirm {
                repo_id,
                onto: onto.into(),
            })
        };
        let tag = || {
            popover(PopoverKind::CreateTagPrompt {
                repo_id,
                target: sha.as_ref().into(),
            })
        };
        let mark = || ContextMenuAction::MarkForComparison {
            repo_id,
            commit_id: sha.clone(),
            label: "topic".into(),
        };
        let copy_name = || ContextMenuAction::CopyBranchName {
            text: "topic".into(),
        };
        let commit = ContextMenuModel::new(vec![
            ContextMenuItem::Header("Commit aaaaaaaa".into()),
            ContextMenuItem::Separator,
            entry(
                "Start file browsing",
                None,
                ContextMenuAction::BrowseRepositoryAtCommit {
                    repo_id,
                    commit_id: sha.clone(),
                },
            ),
            entry(
                "Copy commit SHA",
                Some("C"),
                ContextMenuAction::CopyCommitSha {
                    commit_id: sha.clone(),
                },
            ),
            entry("Copy branch name", None, copy_name()),
            entry("Mark aaaaaaaa for comparison", None, mark()),
            entry("Add tag…", Some("T"), tag()),
            entry(
                "Checkout (detached)",
                Some("D"),
                ContextMenuAction::CheckoutCommit {
                    repo_id,
                    commit_id: sha.clone(),
                },
            ),
            entry(
                "Create branch from this commit",
                None,
                create_branch(sha.as_ref()),
            ),
            entry(
                "Cherry-pick",
                Some("P"),
                ContextMenuAction::CherryPickCommit {
                    repo_id,
                    commit_id: sha.clone(),
                },
            ),
            entry("Rebase main onto topic", Some("B"), rebase("topic")),
            entry(
                "Merge aaaaaaaa into main",
                Some("M"),
                popover(PopoverKind::MergeCommitConfirm {
                    repo_id,
                    commit_id: sha.clone(),
                }),
            ),
            entry(
                "Reset (--hard) to here",
                None,
                popover(PopoverKind::ResetPrompt {
                    repo_id,
                    target: sha.as_ref().into(),
                    mode: ResetMode::Hard,
                }),
            ),
        ]);
        let branch = ContextMenuModel::new(vec![
            ContextMenuItem::Header("Local branch · topic".into()),
            ContextMenuItem::Separator,
            entry(
                "Checkout",
                None,
                ContextMenuAction::CheckoutBranch {
                    repo_id,
                    name: "topic".into(),
                },
            ),
            entry(
                "Push branch…",
                None,
                ContextMenuAction::FetchRemote {
                    repo_id,
                    remote: "origin".into(),
                },
            ),
            entry(
                "Merge topic into main",
                None,
                ContextMenuAction::MergeRef {
                    repo_id,
                    reference: "refs/heads/topic".into(),
                },
            ),
            entry("Rebase main onto topic", None, rebase("refs/heads/topic")),
            entry("Create branch", None, create_branch("refs/heads/topic")),
            entry("Create tag…", None, tag()),
            entry(
                "Rename branch",
                None,
                popover(PopoverKind::RenameBranchPrompt {
                    repo_id,
                    name: "topic".into(),
                    is_current_branch: false,
                }),
            ),
            entry("Mark topic for comparison", None, mark()),
            entry("Copy branch name", None, copy_name()),
        ]);
        (commit, branch)
    }

    #[test]
    fn a_branch_tip_lists_each_operation_once_and_keeps_every_key() {
        let (commit, branch) = branch_tip_sources();
        let menu = model(
            None,
            &commit,
            Some(&branch),
            &tip(),
            "main",
            Language::English,
        );
        let labels = menu.entry_labels();
        // Browse leads; the branch's push and named merge reach the first
        // level; reset folds; each shared operation shows once.
        assert_eq!(
            labels,
            [
                "Start file browsing",
                "Push branch…",
                "Merge topic into main",
                "Rebase main onto topic",
                "Checkout",
                "Checkout (detached)",
                "Create branch from this commit",
                "Cherry-pick",
                "Reset main to this commit",
                "Rename branch",
                "Copy commit SHA",
                "Copy branch name",
                "Mark topic for comparison",
                "Add tag…",
            ]
        );
        let entry_shortcut = |label: &str| {
            menu.items.iter().find_map(|item| match item {
                ContextMenuItem::Entry {
                    label: candidate,
                    shortcut,
                    ..
                } if candidate == label => Some(shortcut.clone()),
                _ => None,
            })
        };
        // The branch's rebase opens the same dialog, so it takes the key.
        assert_eq!(
            entry_shortcut("Rebase main onto topic"),
            Some(Some("B".into()))
        );
        // The branch's merge runs at once; M keeps asking first.
        assert_eq!(entry_shortcut("Merge topic into main"), Some(None));
        let key = |key: &str| {
            super::super::context_menu_shortcut_action(&menu, key)
                .unwrap_or_else(|| panic!("no action for {key}"))
                .clone()
        };
        assert!(matches!(
            key("M"),
            ContextMenuAction::OpenPopover {
                kind: PopoverKind::MergeCommitConfirm { .. }
            }
        ));
        assert!(matches!(
            key("B"),
            ContextMenuAction::OpenPopover {
                kind: PopoverKind::RebaseOntoConfirm { .. }
            }
        ));
        for (shortcut, expected) in ["C", "T", "D", "P"].into_iter().zip([
            "CopyCommitSha",
            "CreateTagPrompt",
            "CheckoutCommit",
            "CherryPickCommit",
        ]) {
            let found = match key(shortcut) {
                ContextMenuAction::CopyCommitSha { .. } => "CopyCommitSha",
                ContextMenuAction::OpenPopover {
                    kind: PopoverKind::CreateTagPrompt { .. },
                } => "CreateTagPrompt",
                ContextMenuAction::CheckoutCommit { .. } => "CheckoutCommit",
                ContextMenuAction::CherryPickCommit { .. } => "CherryPickCommit",
                _ => "other",
            };
            assert_eq!(found, expected, "{shortcut}");
        }

        // Opening the reset group shows its rows beneath it.
        let open = model(
            Some(HistoryActionGroup::Reset),
            &commit,
            Some(&branch),
            &tip(),
            "main",
            Language::English,
        );
        let reset = open
            .entry_labels()
            .iter()
            .position(|label| *label == "Reset (--hard) to here")
            .expect("expanded reset row");
        assert!(reset > 0);
        assert_eq!(open.groups.len(), 1);
    }

    #[test]
    fn undo_commit_stays_in_view_while_reset_modes_fold() {
        let reset = |target: &str| ContextMenuAction::OpenPopover {
            kind: PopoverKind::ResetPrompt {
                repo_id: RepoId(1),
                target: target.into(),
                mode: ResetMode::Soft,
            },
        };
        assert_eq!(block(&reset(tip().as_ref()), &tip()), Block::Reset);
        assert_eq!(block(&reset("parent"), &tip()), Block::Rewrite);
    }

    #[test]
    fn browsing_files_leads_so_enter_never_runs_a_git_operation() {
        let browse = ContextMenuAction::BrowseRepositoryAtCommit {
            repo_id: RepoId(1),
            commit_id: tip(),
        };
        let push = ContextMenuAction::FetchRemote {
            repo_id: RepoId(1),
            remote: "origin".into(),
        };
        assert!(block(&browse, &tip()) < block(&push, &tip()));
        assert_eq!(block(&browse, &tip()), Block::Browse);
    }

    #[test]
    fn unknown_actions_land_in_more_instead_of_disappearing() {
        assert_eq!(
            block(&ContextMenuAction::FetchAll { repo_id: RepoId(1) }, &tip()),
            Block::More
        );
    }

    #[test]
    fn named_branch_entries_replace_their_sha_twins() {
        assert!(Duplicate::Merge.branch_wins());
        assert!(Duplicate::Rebase.branch_wins());
        assert!(!Duplicate::CreateTag.branch_wins());
        assert!(!Duplicate::CopyBranchName("main".into()).branch_wins());
        // The merge key keeps asking first.
        assert!(!Duplicate::Merge.same_operation());
        assert!(Duplicate::Rebase.same_operation());
    }
}
