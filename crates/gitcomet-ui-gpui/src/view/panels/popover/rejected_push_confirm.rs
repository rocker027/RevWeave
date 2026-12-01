use super::*;
use crate::localization::text;

pub(super) fn panel(
    this: &mut PopoverHost,
    prompt: gitcomet_state::model::RejectedPushPrompt,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = this.theme;
    let lease = &prompt.reviewed.lease;
    let enabled = this.state.active_repo == Some(prompt.repo_id)
        && this.state.rejected_push_prompt.as_ref() == Some(&prompt);
    ConfirmDialog::new(
        text(cx, "Push rewritten history?", "要推送改寫後的歷史嗎？"),
        DIALOG_540_WIDTH,
    )
    .mono_value(
        theme,
        format!(
            "{} → {}/{}",
            lease.local_branch, lease.remote, lease.branch
        ),
    )
    .text(
        theme,
        text(cx,
            "The remote branch contains commits outside this branch's history, so a normal push was rejected. Force pushing replaces the remote history and may remove other people's commits. Continue only if this history replacement is intended.",
            "遠端分支含有這個分支歷史之外的提交，因此一般推送遭到拒絕。強制推送會取代遠端歷史，可能移除其他人的提交。請確認這是預期的歷史改寫。"),
    )
    .note(
        theme,
        text(cx,
            "The push uses the reviewed local commit and checks the remote commit. If either branch or the push destination changed, review and push again.",
            "推送會使用本次核對的本機提交，並檢查遠端提交。如果分支或推送目的地已變更，請重新檢查並推送。"),
    )
    .command(
        theme,
        format!(
            "git push --force-with-lease=refs/heads/{}:{} {} {}:refs/heads/{}",
            lease.branch, lease.expected, lease.remote, lease.local_head, lease.branch
        ),
    )
    .render(
        theme,
        dialog_cancel_button("rejected_push_cancel", "rejected_push_cancel_hint", theme, cx),
        components::Button::new(
            "rejected_push_go",
            text(cx, "Force push with lease", "強制推送（含租約檢查）"),
        )
        .style(components::ButtonStyle::Danger)
        .disabled(!enabled)
        .on_click(theme, cx, move |this, _e, window, cx| {
            if this.state.rejected_push_prompt.as_ref() == Some(&prompt)
                && this.state.active_repo == Some(prompt.repo_id)
            {
                this.store.dispatch(Msg::ConfirmRejectedPush {
                    prompt: prompt.clone(),
                });
                this.close_popover_and_restore_focus(window, cx);
            }
        }),
        cx,
    )
}
