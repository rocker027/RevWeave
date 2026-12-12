use crate::localization::Language;
use gitcomet_core::worktree_finish::IntegrationPreview;
use gitcomet_state::model::FinishMode;

/// Each preview compares against the same original target. Once an earlier
/// merge advances it, neither a fast-forward nor a clean merge is guaranteed.
pub(super) fn summary(
    language: Language,
    mode: FinishMode,
    preview: &IntegrationPreview,
    squash: bool,
    later_in_batch: bool,
) -> String {
    let delta = format!("↑ {}   ↓ {}", preview.ahead, preview.behind);
    let dependent = later_in_batch && mode == FinishMode::MergeInto;
    let conflicts = preview.conflict_paths.len();
    if conflicts > 0 {
        let label = if dependent {
            language.text(
                "Possible conflicts with initial target",
                "與起始目標預判衝突",
            )
        } else {
            language.text("Possible conflicts", "預判衝突")
        };
        return format!("{delta} · ⚠ {label} ({conflicts})");
    }
    let label = if dependent {
        language.text("Depends on earlier merges", "依前序合併結果而定")
    } else if mode == FinishMode::RebaseOnto {
        if preview.target_is_ancestor_of_source && !squash {
            language.text("Already based on target", "已基於目標分支")
        } else if squash {
            language.text("Rebase and squash into 1 commit", "變基後壓成 1 筆提交")
        } else if preview.ahead == 0 {
            language.text("Advance source to target", "將來源前進至目標")
        } else {
            return match language {
                Language::English => format!("{delta} · Rebase {} commit(s)", preview.ahead),
                Language::TraditionalChinese => format!("{delta} · 變基 {} 筆提交", preview.ahead),
            };
        }
    } else if preview.source_is_ancestor_of_target
        || (squash && preview.merged_tree.is_some() && preview.merged_tree == preview.target_tree)
    {
        language.text("Nothing new", "沒有新增")
    } else if squash {
        language.text("1 squash commit", "壓成 1 筆提交")
    } else if preview.target_is_ancestor_of_source {
        language.text("Fast-forward", "快轉")
    } else {
        language.text("Merge commit", "合併提交")
    };
    format!("{delta} · {label}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_merges_do_not_promise_individually_possible_fast_forwards() {
        let mut preview = IntegrationPreview {
            ahead: 1,
            target_is_ancestor_of_source: true,
            ..Default::default()
        };
        let label = |p: &IntegrationPreview, mode, later| {
            summary(Language::TraditionalChinese, mode, p, false, later)
        };
        assert_eq!(
            label(&preview, FinishMode::MergeInto, false),
            "↑ 1   ↓ 0 · 快轉"
        );
        assert!(label(&preview, FinishMode::MergeInto, true).contains("依前序合併結果而定"));
        assert!(label(&preview, FinishMode::RebaseOnto, true).contains("已基於目標分支"));
        preview.conflict_paths.push("file".into());
        assert!(label(&preview, FinishMode::MergeInto, true).contains("與起始目標預判衝突 (1)"));
    }
}
