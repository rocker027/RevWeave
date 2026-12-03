use super::*;

/// Reorganize graph actions without rebuilding their targets or presentation metadata.
pub(super) fn model(
    this: &PopoverHost,
    source: ContextMenuModel,
    target: Option<HistoryMenuRef>,
    language: Language,
) -> ContextMenuModel {
    let mut result = ContextMenuModel::new(Vec::new());
    result.shortcut_actions = source
        .items
        .iter()
        .filter_map(|item| match item {
            ContextMenuItem::Entry {
                shortcut: Some(shortcut),
                disabled,
                action,
                ..
            } => Some((shortcut.clone(), *disabled, action.as_ref().clone())),
            _ => None,
        })
        .collect();
    // A linked branch exposes the four cleanup choices together, including deleting only
    // the remote. Unlinked refs retain their regular Delete group.
    let has_worktree_cleanup = source.items.iter().any(|item| matches!(item,
        ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(),
            ContextMenuAction::OpenPopover { kind: PopoverKind::BranchWorktreeCleanupConfirm { .. } })));
    let mut buckets: [Vec<usize>; 5] = Default::default();
    for (index, item) in source.items.iter().enumerate() {
        match item {
            ContextMenuItem::Entry { action, .. } => {
                if let Some(group) = action_group(action, has_worktree_cleanup) {
                    buckets[group as usize].push(index);
                } else {
                    append_item(&mut result, &source, index);
                }
            }
            ContextMenuItem::Header(_)
            | ContextMenuItem::Description(_)
            | ContextMenuItem::Label(_) => {
                append_item(&mut result, &source, index);
            }
            _ => {}
        }
    }
    for (group, key, en, zh) in [
        (
            HistoryActionGroup::Manage,
            "manage",
            "Create and manage",
            "建立與管理",
        ),
        (
            HistoryActionGroup::Sync,
            "sync",
            "Remote and tracking",
            "遠端與追蹤",
        ),
        (
            HistoryActionGroup::CopyCompare,
            "copy",
            "Copy and compare",
            "複製與比較",
        ),
        (
            HistoryActionGroup::History,
            "history",
            "Integrate and edit history",
            "整合與編輯歷史",
        ),
        (HistoryActionGroup::Delete, "delete", "Delete", "刪除"),
    ] {
        let entries = &buckets[group as usize];
        if entries.is_empty() {
            continue;
        }
        let expanded =
            this.expanded_history_action_group.as_ref() == Some(&(target.clone(), group));
        let start = result.items.len();
        result
            .entry_debug_selectors
            .insert(start, format!("context_menu_graph_group_{key}").into());
        result.items.push(ContextMenuItem::Entry {
            label: language.text(en, zh).into(),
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
                target: target.clone(),
                group,
            }),
        });
        if expanded {
            for &index in entries {
                result.entry_depths.insert(result.items.len(), 1);
                append_item(&mut result, &source, index);
            }
        }
        result.groups.push(start..result.items.len());
    }
    result
}

fn append_item(result: &mut ContextMenuModel, source: &ContextMenuModel, old: usize) {
    let new = result.items.len();
    result.items.push(source.items[old].clone());
    for (from, to) in [
        (&source.entry_tooltips, &mut result.entry_tooltips),
        (
            &source.entry_debug_selectors,
            &mut result.entry_debug_selectors,
        ),
        (&source.entry_source_labels, &mut result.entry_source_labels),
    ] {
        if let Some(value) = from.get(&old) {
            to.insert(new, value.clone());
        }
    }
}

fn action_group(
    action: &ContextMenuAction,
    has_worktree_cleanup: bool,
) -> Option<HistoryActionGroup> {
    use HistoryActionGroup::*;
    match action {
        ContextMenuAction::BrowseRepositoryAtCommit { .. }
        | ContextMenuAction::OpenRepo { .. }
        | ContextMenuAction::CheckoutBranch { .. }
        | ContextMenuAction::CheckoutCommit { .. }
        | ContextMenuAction::CopyBranchName { .. }
        | ContextMenuAction::CopyCommitSha { .. }
        | ContextMenuAction::CherryPickCommit { .. }
        | ContextMenuAction::OpenInteractiveCherryPickSetup { .. }
        | ContextMenuAction::LoadInteractiveRebaseSetup { .. }
        | ContextMenuAction::MergeRef { .. } => None,
        // Copying the titles of a multi-selection stays beside Copy SHA; a
        // single title waits in the copy group.
        ContextMenuAction::CopyCommitTitles { commit_ids, .. } if commit_ids.len() > 1 => None,
        ContextMenuAction::CopyText { .. }
        | ContextMenuAction::CopyCommitTitles { .. }
        | ContextMenuAction::MarkForComparison { .. }
        | ContextMenuAction::CompareWithMarked { .. }
        | ContextMenuAction::CompareWithMergeBase { .. }
        | ContextMenuAction::CompareWithWorkingTree { .. }
        | ContextMenuAction::ExportPatch { .. } => Some(CopyCompare),
        ContextMenuAction::FetchAll { .. }
        | ContextMenuAction::FetchRemote { .. }
        | ContextMenuAction::Pull { .. }
        | ContextMenuAction::PullBranch { .. }
        | ContextMenuAction::Push { .. }
        | ContextMenuAction::PushBranch { .. }
        | ContextMenuAction::PushWithTags { .. }
        | ContextMenuAction::PushTag { .. }
        | ContextMenuAction::SetUpstreamBranch { .. }
        | ContextMenuAction::UnsetUpstreamBranch { .. } => Some(Sync),
        ContextMenuAction::DeleteBranch { .. }
        | ContextMenuAction::DeleteTag { .. }
        | ContextMenuAction::DeleteRemoteTag { .. } => Some(Delete),
        ContextMenuAction::OpenPopover { kind } => match kind {
            PopoverKind::BranchWorktreeCleanupConfirm { .. } => None,
            PopoverKind::Repo {
                kind: RepoPopoverKind::Remote(RemotePopoverKind::DeleteBranchConfirm { .. }),
                ..
            } if has_worktree_cleanup => None,
            PopoverKind::BranchDeleteConfirm { .. }
            | PopoverKind::ForceDeleteBranchConfirm(_)
            | PopoverKind::Repo {
                kind: RepoPopoverKind::Remote(RemotePopoverKind::DeleteBranchConfirm { .. }),
                ..
            } => Some(Delete),
            PopoverKind::ResetPrompt { .. }
            | PopoverKind::RebaseOntoConfirm { .. }
            | PopoverKind::MergeCommitConfirm { .. } => Some(History),
            PopoverKind::CheckoutRemoteBranchPrompt { .. }
            | PopoverKind::CreateBranchFromRefPrompt { .. } => None,
            PopoverKind::PushSetUpstreamPrompt { .. } | PopoverKind::ForcePushConfirm { .. } => {
                Some(Sync)
            }
            _ => Some(Manage),
        },
        ContextMenuAction::RevertCommit { .. }
        | ContextMenuAction::SquashRef { .. }
        | ContextMenuAction::SquashSelectedCommits { .. }
        | ContextMenuAction::EditCommitMessage { .. }
        | ContextMenuAction::CreateFixupCommit { .. }
        | ContextMenuAction::Bisect { .. } => Some(History),
        _ => Some(Manage),
    }
}
