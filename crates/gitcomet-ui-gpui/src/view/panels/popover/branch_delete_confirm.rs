use super::*;
use crate::kit::interaction as controls;
use crate::localization::text;

pub(super) fn panel(
    this: &mut PopoverHost,
    repo_id: RepoId,
    local: Option<String>,
    remote: Option<(String, String)>,
    expected_local: Option<CommitId>,
    expected_remote: Option<CommitId>,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = this.theme;
    let both = local.is_some() && remote.is_some();
    let mut dialog = ConfirmDialog::new(
        if both {
            text(
                cx,
                "Delete local and remote branches?",
                "要刪除本機與遠端分支嗎？",
            )
        } else {
            text(cx, "Delete local branch?", "要刪除本機分支嗎？")
        },
        DIALOG_540_WIDTH,
    );
    if let Some(local) = &local {
        dialog = dialog.mono_value(theme, format!("refs/heads/{local}"));
    }
    if let Some((remote, branch)) = &remote {
        dialog = dialog.mono_value(theme, format!("{remote}: refs/heads/{branch}"));
    }
    dialog = dialog.text(
        theme,
        if both {
            text(cx,
                "By default, both branches must be merged into the current HEAD. The remote must still match its last fetched version. This deletes the remote branch for everyone. If remote deletion fails, the local branch is kept. If the final local deletion fails, the error identifies the remote branch already deleted.",
                "預設只刪除已合併至目前 HEAD 的本機與遠端分支。遠端須維持上次抓取的版本。刪除遠端分支會影響所有使用該遠端的人。遠端刪除失敗時會保留本機分支。最後刪除本機失敗時，錯誤訊息會說明遠端分支已刪除。")
        } else {
            text(cx, "This deletes the local branch. A branch that is not fully merged requires a separate force-delete confirmation.", "這會刪除本機分支。尚未完全合併的分支須另外確認強制刪除。")
        },
    );
    let force = both && this.branch_delete_include_unmerged;
    if both {
        dialog = dialog.section(
            checkbox_row(
                "branch_delete_include_unmerged",
                "branch_delete_include_unmerged",
                text(cx, "Include unmerged branches", "包含尚未合併的分支"),
                force,
                &this.branch_delete_include_unmerged_focus_handle,
                theme,
                cx,
            )
            .on_activate(
                false,
                controls::ControlActivation::Action,
                cx.listener(|this, _e: &ClickEvent, _w, cx| {
                    this.branch_delete_include_unmerged = !this.branch_delete_include_unmerged;
                    cx.notify();
                }),
            ),
        );
        if force {
            dialog = dialog.note(theme, text(cx,
                "This also deletes branches containing commits absent from the current HEAD. Checked-out branches remain protected, and the remote version is still verified.",
                "即使分支含有目前 HEAD 未包含的提交，也會刪除。使用中的本機分支仍受保護，並會繼續核對遠端版本。"));
        }
    }
    let enabled =
        local.is_some() && (!both || (expected_local.is_some() && expected_remote.is_some()));
    dialog.render(
        theme,
        dialog_cancel_button(
            "branch_delete_cancel",
            "branch_delete_cancel_hint",
            theme,
            cx,
        ),
        components::Button::new("branch_delete_go", text(cx, "Delete", "刪除"))
            .style(components::ButtonStyle::Danger)
            .disabled(!enabled)
            .on_click(theme, cx, move |this, _e, window, cx| {
                match (&local, &remote) {
                    (Some(local), Some((remote, branch))) => {
                        if let (Some(expected_local), Some(expected_remote)) =
                            (&expected_local, &expected_remote)
                        {
                            this.store.dispatch(Msg::DeleteLocalAndRemoteBranch {
                                repo_id,
                                local: local.clone(),
                                remote: remote.clone(),
                                branch: branch.clone(),
                                expected_local: expected_local.clone(),
                                expected_remote: expected_remote.clone(),
                                force,
                            });
                        }
                    }
                    (Some(name), None) => {
                        this.store.dispatch(Msg::DeleteBranch {
                            repo_id,
                            name: name.clone(),
                        });
                    }
                    _ => {}
                }
                this.close_popover_and_restore_focus(window, cx);
            }),
        cx,
    )
}
