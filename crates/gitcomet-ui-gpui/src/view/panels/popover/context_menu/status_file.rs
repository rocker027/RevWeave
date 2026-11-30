use super::*;
use crate::localization::Language;

use crate::kit::components::secondary_shortcut;

pub(super) fn model(
    this: &PopoverHost,
    repo_id: RepoId,
    area: DiffArea,
    path: &std::path::Path,
    cx: &gpui::Context<PopoverHost>,
    language: Language,
) -> ContextMenuModel {
    let (use_selection, selected_count) = {
        let pane = this.details_pane.read(cx);
        let selection = pane
            .status_multi_selection
            .get(&repo_id)
            .map(|sel| sel.selected_paths_for_area(area))
            .unwrap_or(&[]);

        let use_selection = selection.len() > 1 && selection.iter().any(|p| p.as_path() == path);
        let selected_count = if use_selection { selection.len() } else { 1 };
        (use_selection, selected_count)
    };

    // A file git reports as deleted has nothing on disk to open in the editor.
    let is_deleted = this
        .state
        .repos
        .iter()
        .find(|r| r.id == repo_id)
        .is_some_and(|repo| {
            matches!(
                repo.status_entry_for_path(area, path).map(|s| s.kind),
                Some(gitcomet_core::domain::FileStatusKind::Deleted)
            )
        });

    let (is_conflicted, is_unstaged_conflicted) = this
        .state
        .repos
        .iter()
        .find(|r| r.id == repo_id)
        .map(|repo| {
            let unstaged_kind = repo
                .status_entry_for_path(DiffArea::Unstaged, path)
                .map(|status| status.kind);
            let staged_kind = repo
                .status_entry_for_path(DiffArea::Staged, path)
                .map(|status| status.kind);

            (
                matches!(
                    unstaged_kind,
                    Some(gitcomet_core::domain::FileStatusKind::Conflicted)
                ) || matches!(
                    staged_kind,
                    Some(gitcomet_core::domain::FileStatusKind::Conflicted)
                ),
                matches!(
                    unstaged_kind,
                    Some(gitcomet_core::domain::FileStatusKind::Conflicted)
                ),
            )
        })
        .unwrap_or((false, false));

    let submodule_menu_state = this
        .state
        .repos
        .iter()
        .find(|repo| repo.id == repo_id)
        .and_then(|repo| {
            let status_entry = repo.status_entry_for_path(area, path)?;
            if status_entry.kind == gitcomet_core::domain::FileStatusKind::Untracked {
                return None;
            }

            let menu_state = submodule::menu_state(this, repo_id, path);
            if menu_state.status.is_some() || repo.spec.workdir.join(path).is_dir() {
                Some(menu_state)
            } else {
                None
            }
        });

    if let Some(submodule_menu_state) = submodule_menu_state {
        return submodule_status_model(
            this,
            repo_id,
            area,
            path,
            use_selection,
            selected_count,
            is_conflicted,
            submodule_menu_state,
            language,
        );
    }

    // Same helper the dialog seeds itself from, so the entry can never offer an
    // action the dialog would then refuse.
    let can_add_to_gitignore = this
        .add_to_gitignore_target(repo_id, area, &path.to_path_buf(), cx)
        .is_some();

    let mut items = vec![ContextMenuItem::Header(
        path.file_name()
            .and_then(|p| p.to_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| format!("{path:?}"))
            .into(),
    )];
    items.push(ContextMenuItem::Label(
        components::ContextMenuText::path_single_line(path.display().to_string()),
    ));
    items.push(ContextMenuItem::Separator);

    if is_conflicted {
        items.push(ContextMenuItem::Entry {
            label: language.text("Resolve conflicts", "解決衝突").into(),
            icon: Some("icons/pencil.svg".into()),
            shortcut: None,
            disabled: false,
            action: Box::new(ContextMenuAction::SelectConflictDiff {
                repo_id,
                path: path.to_path_buf(),
            }),
        });
    }

    items.push(ContextMenuItem::Entry {
        label: language.text("Open file", "開啟檔案").into(),
        icon: Some("icons/file.svg".into()),
        shortcut: None,
        disabled: false,
        action: Box::new(ContextMenuAction::OpenFile {
            repo_id,
            path: path.to_path_buf(),
        }),
    });
    items.push(ContextMenuItem::Entry {
        label: language.text("Edit file", "編輯檔案").into(),
        icon: Some("icons/pencil.svg".into()),
        shortcut: None,
        disabled: is_deleted || crate::view::should_bypass_text_file_preview_for_path(path),
        action: Box::new(ContextMenuAction::EditFile {
            repo_id,
            path: path.to_path_buf(),
        }),
    });
    // Shown only while the editor is holding unsaved text for this file, so it
    // cannot be mistaken for the "Discard changes" that reverts the file itself.
    if this
        .diff_renderer
        .read(cx)
        .file_edits_are_unsaved_for(repo_id, path)
    {
        items.push(ContextMenuItem::Entry {
            label: language
                .text("Discard unsaved edits", "捨棄未儲存的編輯")
                .into(),
            icon: Some("icons/undo.svg".into()),
            shortcut: None,
            disabled: false,
            action: Box::new(ContextMenuAction::DiscardFileEdits {
                repo_id,
                path: path.to_path_buf(),
            }),
        });
    }
    items.push(ContextMenuItem::Entry {
        label: language.text("Open file location", "開啟檔案位置").into(),
        icon: Some("icons/folder.svg".into()),
        shortcut: None,
        disabled: false,
        action: Box::new(ContextMenuAction::OpenFileLocation {
            repo_id,
            path: path.to_path_buf(),
        }),
    });
    if this.external_editor_available() {
        items.push(ContextMenuItem::Entry {
            label: language
                .text("Open in code editor", "在程式碼編輯器中開啟")
                .into(),
            icon: Some("icons/open_external.svg".into()),
            shortcut: Some(secondary_shortcut("E").into()),
            disabled: false,
            action: Box::new(ContextMenuAction::OpenInCodeEditor {
                repo_id: Some(repo_id),
                path: path.to_path_buf(),
            }),
        });
    }
    items.push(ContextMenuItem::Entry {
        label: language.text("File history", "檔案歷史").into(),
        icon: Some("icons/refresh.svg".into()),
        shortcut: Some(secondary_shortcut("H").into()),
        disabled: false,
        action: Box::new(ContextMenuAction::OpenFileHistory {
            repo_id,
            path: path.to_path_buf(),
        }),
    });
    if is_conflicted {
        items.push(ContextMenuItem::Separator);
        push_conflict_resolve_entries(
            &mut items,
            repo_id,
            area,
            path,
            use_selection,
            selected_count,
            is_unstaged_conflicted,
            language,
        );
    } else {
        match area {
            DiffArea::Unstaged => items.push(ContextMenuItem::Entry {
                label: if use_selection {
                    format!("{} ({selected_count})", language.text("Stage", "暫存")).into()
                } else {
                    language.text("Stage", "暫存").into()
                },
                icon: Some("icons/plus.svg".into()),
                shortcut: Some(secondary_shortcut("S").into()),
                disabled: false,
                action: Box::new(ContextMenuAction::StageSelectionOrPath {
                    repo_id,
                    area,
                    path: path.to_path_buf(),
                }),
            }),
            DiffArea::Staged => items.push(ContextMenuItem::Entry {
                label: if use_selection {
                    format!(
                        "{} ({selected_count})",
                        language.text("Unstage", "取消暫存")
                    )
                    .into()
                } else {
                    language.text("Unstage", "取消暫存").into()
                },
                icon: Some("icons/minus.svg".into()),
                shortcut: Some(secondary_shortcut("U").into()),
                disabled: false,
                action: Box::new(ContextMenuAction::UnstageSelectionOrPath {
                    repo_id,
                    area,
                    path: path.to_path_buf(),
                }),
            }),
        };
    }

    if !is_conflicted {
        let paths: Arc<[std::path::PathBuf]> = if use_selection {
            this.details_pane.read(cx).status_multi_selection[&repo_id]
                .selected_paths_for_area(area)
                .into()
        } else {
            vec![path.to_path_buf()].into()
        };
        let repo = this.state.repos.iter().find(|repo| repo.id == repo_id);
        let selected: rustc_hash::FxHashSet<_> = paths.iter().collect();
        let supported = repo.is_some_and(|repo| {
            [DiffArea::Staged, DiffArea::Unstaged]
                .into_iter()
                .all(|lane| {
                    repo.status_entries_for_area(lane)
                        .into_iter()
                        .flatten()
                        .all(|entry| {
                            use gitcomet_core::domain::FileStatusKind;
                            !selected.contains(&entry.path)
                                || (!matches!(
                                    entry.kind,
                                    FileStatusKind::Renamed | FileStatusKind::Conflicted
                                ) && !(entry.kind == FileStatusKind::Deleted
                                    && lane == DiffArea::Staged))
                        })
                })
        });
        items.push(ContextMenuItem::Entry {
            label: format!(
                "{} ({selected_count})…",
                language.text("Stash selected files", "貯藏選取的檔案")
            )
            .into(),
            icon: None,
            shortcut: None,
            disabled: !supported,
            action: Box::new(ContextMenuAction::OpenPopover {
                kind: PopoverKind::StashFilesPrompt { repo_id, paths },
            }),
        });
    }

    // Unstaged lists only: Discard shares Ctrl/Cmd+U with the staged list's
    // Unstage, so one menu never shows both. Validated when it runs; a
    // conflict is discarded by keeping ours.
    if area == DiffArea::Unstaged {
        items.push(discard_changes_entry(
            repo_id,
            area,
            path,
            use_selection,
            selected_count,
            false,
            language,
        ));
    }

    // Only untracked paths: `.gitignore` has no effect on anything already in
    // the index, so offering this for a tracked file would write a line that
    // changes nothing and leave the row exactly where it was. Hidden rather
    // than disabled — there is no action to explain.
    if can_add_to_gitignore {
        items.push(ContextMenuItem::Entry {
            label: if use_selection {
                match language {
                    Language::English => format!("Add {selected_count} files to .gitignore…"),
                    Language::TraditionalChinese => {
                        format!("將 {selected_count} 個檔案加入 .gitignore…")
                    }
                }
                .into()
            } else {
                language
                    .text("Add to .gitignore…", "加入 .gitignore…")
                    .into()
            },
            icon: Some("icons/unlink.svg".into()),
            shortcut: None,
            disabled: false,
            action: Box::new(ContextMenuAction::AddToGitignoreSelectionOrPath {
                repo_id,
                area,
                path: path.to_path_buf(),
            }),
        });
    }

    if let Some(repo) = this.state.repos.iter().find(|r| r.id == repo_id) {
        let paths = if use_selection {
            this.details_pane
                .read(cx)
                .status_multi_selection
                .get(&repo_id)
                .map(|sel| sel.selected_paths_for_area(area).to_vec())
                .unwrap_or_default()
        } else {
            vec![path.to_path_buf()]
        };
        let is_untracked = matches!(
            repo.status_entry_for_path(area, path).map(|s| s.kind),
            Some(gitcomet_core::domain::FileStatusKind::Untracked)
        );
        items.extend(super::large_file::status_file_items(
            &this.state,
            repo,
            area,
            path,
            &paths,
            is_untracked,
        ));
        items.extend(super::annex::status_file_items(
            &this.state,
            repo,
            area,
            path,
            &paths,
            is_untracked,
        ));
    }

    items.push(ContextMenuItem::Separator);
    // The working-tree file is referenced by the current branch: a permalink
    // points at the last committed version, which is what reviewers can open.
    let file_permalink = this
        .state
        .repos
        .iter()
        .find(|repo| repo.id == repo_id)
        .and_then(
            |repo| match (&repo.remotes, &repo.head_branch, &repo.remote_branches) {
                (Loadable::Ready(remotes), Loadable::Ready(head), remote_branches)
                    if !head.is_empty() && head != "HEAD" =>
                {
                    // A `blob/<branch>` permalink only resolves while the branch
                    // exists on the permalink's remote; a local-only branch would
                    // point at a nonexistent source, so skip the action there.
                    let branch_is_pushed = match remote_branches {
                        Loadable::Ready(remote_branches) => {
                            crate::view::permalink::branch_exists_on_permalink_remote(
                                remotes,
                                remote_branches,
                                head,
                            )
                        }
                        // Remote branches not loaded yet: keep offering the
                        // permalink rather than hiding it on incomplete data.
                        _ => true,
                    };
                    branch_is_pushed.then(|| {
                        crate::view::permalink::file_permalink(
                            remotes,
                            head,
                            &path.display().to_string(),
                        )
                    })?
                }
                _ => None,
            },
        );
    if let Some(permalink) = file_permalink {
        items.push(ContextMenuItem::Entry {
            label: language
                .text("Copy file permalink", "複製檔案的永久連結")
                .into(),
            icon: Some("icons/copy.svg".into()),
            shortcut: None,
            disabled: false,
            action: Box::new(ContextMenuAction::CopyText { text: permalink }),
        });
    }
    // The diff panel's Ctrl+Shift+C has always copied the repo-relative path,
    // so the label sits on the entry that matches it.
    push_copy_path_entries(
        &mut items,
        this,
        repo_id,
        path,
        Some(secondary_shortcut("Shift+C").into()),
        language,
    );

    ContextMenuModel::new(items)
}

/// The menu the "Resolve…" button on a conflicted row opens: only the ways
/// to resolve it. A submodule keeps its full menu.
pub(super) fn conflict_model(
    this: &PopoverHost,
    repo_id: RepoId,
    area: DiffArea,
    path: &std::path::Path,
    cx: &gpui::Context<PopoverHost>,
    language: Language,
) -> ContextMenuModel {
    let Some(repo) = this.state.repos.iter().find(|r| r.id == repo_id) else {
        return model(this, repo_id, area, path, cx, language);
    };
    let is_unstaged_conflicted = matches!(
        repo.status_entry_for_path(DiffArea::Unstaged, path)
            .map(|status| status.kind),
        Some(gitcomet_core::domain::FileStatusKind::Conflicted)
    );
    let is_submodule = submodule::menu_state(this, repo_id, path).status.is_some()
        || repo.spec.workdir.join(path).is_dir();
    if !is_unstaged_conflicted || is_submodule {
        return model(this, repo_id, area, path, cx, language);
    }

    let selection_len = {
        let pane = this.details_pane.read(cx);
        let selection = pane
            .status_multi_selection
            .get(&repo_id)
            .map(|sel| sel.selected_paths_for_area(area))
            .unwrap_or(&[]);
        (selection.len() > 1 && selection.iter().any(|p| p.as_path() == path))
            .then_some(selection.len())
    };
    let use_selection = selection_len.is_some();
    let selected_count = selection_len.unwrap_or(1);

    let mut items = vec![ContextMenuItem::Header(
        path.file_name()
            .and_then(|p| p.to_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| format!("{path:?}"))
            .into(),
    )];
    items.push(ContextMenuItem::Label(
        components::ContextMenuText::path_single_line(path.display().to_string()),
    ));
    items.push(ContextMenuItem::Separator);
    push_conflict_resolve_entries(
        &mut items,
        repo_id,
        area,
        path,
        use_selection,
        selected_count,
        true,
        language,
    );
    items.push(ContextMenuItem::Separator);
    items.push(discard_changes_entry(
        repo_id,
        area,
        path,
        use_selection,
        selected_count,
        false,
        language,
    ));
    ContextMenuModel::new(items)
}

/// Ours, theirs and mergetool: shared by the row menu and the "Resolve…"
/// menu so the two cannot drift apart. Opening the resolver is the row's
/// left click, so this does not offer it.
#[allow(clippy::too_many_arguments)]
fn push_conflict_resolve_entries(
    items: &mut Vec<ContextMenuItem>,
    repo_id: RepoId,
    area: DiffArea,
    path: &std::path::Path,
    use_selection: bool,
    selected_count: usize,
    is_unstaged_conflicted: bool,
    language: Language,
) {
    let n = selected_count;
    items.push(ContextMenuItem::Entry {
        label: if use_selection {
            match language {
                Language::English => format!("Resolve selected using ours ({n})"),
                Language::TraditionalChinese => format!("以本方版本解決所選衝突（{n}）"),
            }
            .into()
        } else {
            language
                .text("Resolve using ours", "以本方版本解決衝突")
                .into()
        },
        icon: Some("icons/arrow_left.svg".into()),
        shortcut: Some(secondary_shortcut("O").into()),
        disabled: false,
        action: Box::new(ContextMenuAction::CheckoutConflictSideSelectionOrPath {
            repo_id,
            area,
            path: path.to_path_buf(),
            side: gitcomet_core::services::ConflictSide::Ours,
        }),
    });
    items.push(ContextMenuItem::Entry {
        label: if use_selection {
            match language {
                Language::English => format!("Resolve selected using theirs ({n})"),
                Language::TraditionalChinese => format!("以對方版本解決所選衝突（{n}）"),
            }
            .into()
        } else {
            language
                .text("Resolve using theirs", "以對方版本解決衝突")
                .into()
        },
        icon: Some("icons/arrow_right.svg".into()),
        shortcut: Some(secondary_shortcut("T").into()),
        disabled: false,
        action: Box::new(ContextMenuAction::CheckoutConflictSideSelectionOrPath {
            repo_id,
            area,
            path: path.to_path_buf(),
            side: gitcomet_core::services::ConflictSide::Theirs,
        }),
    });

    if area == DiffArea::Unstaged && is_unstaged_conflicted {
        let can_launch_external_mergetool = !use_selection;
        items.push(ContextMenuItem::Entry {
            label: if can_launch_external_mergetool {
                language
                    .text("Open external mergetool", "開啟外部合併工具")
                    .into()
            } else {
                language
                    .text(
                        "Open external mergetool (select 1 file)",
                        "開啟外部合併工具（請選取 1 個檔案）",
                    )
                    .into()
            },
            icon: Some("icons/open_external.svg".into()),
            shortcut: None,
            disabled: !can_launch_external_mergetool,
            action: Box::new(ContextMenuAction::LaunchMergetool {
                repo_id,
                path: path.to_path_buf(),
            }),
        });
    }
}

fn discard_changes_entry(
    repo_id: RepoId,
    area: DiffArea,
    path: &std::path::Path,
    use_selection: bool,
    selected_count: usize,
    disabled: bool,
    language: Language,
) -> ContextMenuItem {
    ContextMenuItem::Entry {
        label: if use_selection {
            format!("{} ({selected_count})", language.text("Discard", "捨棄")).into()
        } else {
            language.text("Discard changes", "捨棄變更").into()
        },
        icon: Some("icons/refresh.svg".into()),
        shortcut: Some(secondary_shortcut("U").into()),
        disabled,
        action: Box::new(ContextMenuAction::DiscardWorktreeChangesSelectionOrPath {
            repo_id,
            area,
            path: path.to_path_buf(),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn submodule_status_model(
    this: &PopoverHost,
    repo_id: RepoId,
    area: DiffArea,
    path: &std::path::Path,
    use_selection: bool,
    selected_count: usize,
    is_conflicted: bool,
    submodule_menu_state: submodule::SubmoduleMenuState,
    language: Language,
) -> ContextMenuModel {
    let mut items = vec![ContextMenuItem::Header(
        language.text("Submodule", "子模組").into(),
    )];
    items.push(ContextMenuItem::Label(path.display().to_string().into()));
    if let Some(status_label) = submodule::status_label(submodule_menu_state.status) {
        items.push(ContextMenuItem::Label(status_label.into()));
    }
    items.push(ContextMenuItem::Separator);

    items.push(ContextMenuItem::Entry {
        label: language.text("Open submodule", "開啟子模組").into(),
        icon: Some("icons/open_external.svg".into()),
        shortcut: None,
        disabled: !submodule_menu_state.can_open,
        action: Box::new(ContextMenuAction::OpenRepo {
            path: submodule_menu_state.open_path.clone().unwrap_or_default(),
        }),
    });
    if this.external_editor_available() {
        items.push(ContextMenuItem::Entry {
            label: language
                .text("Open in code editor", "在程式碼編輯器中開啟")
                .into(),
            icon: Some("icons/open_external.svg".into()),
            shortcut: Some(secondary_shortcut("E").into()),
            disabled: !submodule_menu_state.can_open,
            action: Box::new(ContextMenuAction::OpenInCodeEditor {
                repo_id: Some(repo_id),
                path: path.to_path_buf(),
            }),
        });
    }
    if submodule_menu_state.show_load {
        items.push(ContextMenuItem::Entry {
            label: language.text("Load submodule", "載入子模組").into(),
            icon: Some("icons/plus.svg".into()),
            shortcut: None,
            disabled: false,
            action: Box::new(ContextMenuAction::LoadSubmodule {
                repo_id,
                path: path.to_path_buf(),
            }),
        });
    }
    items.push(ContextMenuItem::Entry {
        label: language.text("Change pointer…", "變更指標…").into(),
        icon: Some("icons/swap.svg".into()),
        shortcut: None,
        disabled: !submodule_menu_state.can_change_pointer,
        action: Box::new(ContextMenuAction::OpenPopover {
            kind: PopoverKind::submodule(
                repo_id,
                SubmodulePopoverKind::ChangePointerPrompt {
                    path: path.to_path_buf(),
                },
            ),
        }),
    });
    items.push(ContextMenuItem::Entry {
        label: language.text("Remove…", "移除…").into(),
        icon: Some("icons/trash.svg".into()),
        shortcut: None,
        disabled: false,
        action: Box::new(ContextMenuAction::OpenPopover {
            kind: PopoverKind::submodule(
                repo_id,
                SubmodulePopoverKind::RemoveConfirm {
                    path: path.to_path_buf(),
                },
            ),
        }),
    });

    if !is_conflicted {
        items.push(ContextMenuItem::Separator);
        match area {
            DiffArea::Unstaged => items.push(ContextMenuItem::Entry {
                label: if use_selection {
                    format!("{} ({selected_count})", language.text("Stage", "暫存")).into()
                } else {
                    language.text("Stage", "暫存").into()
                },
                icon: Some("icons/plus.svg".into()),
                shortcut: Some(secondary_shortcut("S").into()),
                disabled: false,
                action: Box::new(ContextMenuAction::StageSelectionOrPath {
                    repo_id,
                    area,
                    path: path.to_path_buf(),
                }),
            }),
            DiffArea::Staged => items.push(ContextMenuItem::Entry {
                label: if use_selection {
                    format!(
                        "{} ({selected_count})",
                        language.text("Unstage", "取消暫存")
                    )
                    .into()
                } else {
                    language.text("Unstage", "取消暫存").into()
                },
                icon: Some("icons/minus.svg".into()),
                shortcut: Some(secondary_shortcut("U").into()),
                disabled: false,
                action: Box::new(ContextMenuAction::UnstageSelectionOrPath {
                    repo_id,
                    area,
                    path: path.to_path_buf(),
                }),
            }),
        }
    }

    // Unstaged list only, as in the file menu: Ctrl/Cmd+U is Unstage there.
    if area == DiffArea::Unstaged {
        items.push(discard_changes_entry(
            repo_id,
            area,
            path,
            use_selection,
            selected_count,
            is_conflicted,
            language,
        ));
    }

    items.push(ContextMenuItem::Separator);
    push_copy_path_entries(
        &mut items,
        this,
        repo_id,
        path,
        Some(secondary_shortcut("Shift+C").into()),
        language,
    );

    ContextMenuModel::new(items)
}
