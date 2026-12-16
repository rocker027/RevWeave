//! The same Git observations drive the ordinary sequencer and Finish reports.
//! A row opens a live diff. It never stages, continues or dispatches a repair.
use super::*;
use crate::localization::Language;
use gitcomet_core::domain::{DiffArea, DiffTarget};
use gitcomet_state::model::{RepairEvidence, RepairFile, RepairReport};
use gitcomet_state::store::orca_merge_repair::SequencerRepair;

mod sequencer;
pub(super) use sequencer::Panel;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Inspect {
    pub(super) report: Arc<RepairReport>,
    index: usize,
    area: DiffArea,
}

impl Inspect {
    pub(super) fn file(&self) -> Option<&RepairFile> {
        self.report
            .files
            .get(self.index)
            .filter(|f| f.inspectable())
    }

    pub(super) fn selection(&self, repo_id: RepoId) -> Option<Msg> {
        let file = self.file()?;
        let path = file.path.clone();
        if file.unmerged {
            Some(Msg::SelectConflictDiff { repo_id, path })
        } else {
            Some(Msg::SelectDiff {
                repo_id,
                target: DiffTarget::working_tree(path, self.area),
            })
        }
    }
}

fn file_label(file: &RepairFile, verified: bool, lang: Language) -> String {
    let mut labels = vec![if file.original {
        lang.text("Original", "原衝突")
    } else {
        lang.text("Extra change", "額外異動")
    }];
    if file.unmerged {
        labels.push(lang.text("Unmerged", "未合併"));
    }
    if file.markers {
        labels.push(lang.text("Markers remain", "仍有衝突標記"));
    }
    if file.original && !file.unresolved() && verified {
        labels.push(lang.text("Cleared in Git", "Git 已無衝突"));
    }
    if file.untracked {
        labels.push(lang.text("Untracked", "未追蹤"));
    }
    if !file.inspectable() {
        labels.push(if verified {
            lang.text("No current diff", "目前無差異")
        } else {
            lang.text("Unverified", "無法確認")
        });
    }
    format!("{}  ·  {:?}", labels.join(" · "), file.path)
}

pub(super) fn render<V: 'static>(
    report: Arc<RepairReport>,
    theme: AppTheme,
    lang: Language,
    cx: &mut gpui::Context<V>,
    inspect: impl Fn(&mut V, Inspect, &mut Window, &mut gpui::Context<V>) + Copy + 'static,
) -> gpui::Div {
    let count = |pred: fn(&RepairFile) -> bool| report.files.iter().filter(|f| pred(f)).count();
    let original = count(|f| f.original);
    let remaining = count(RepairFile::unresolved);
    let staged = count(|f| f.staged);
    let extra = report.files.len() - original;
    let heading = match lang {
        Language::English => format!(
            "Original {original}  ·  Unresolved {remaining}  ·  Staged {staged}  ·  Extra paths {extra}"
        ),
        Language::TraditionalChinese => format!(
            "原衝突 {original}  ·  待解 {remaining}  ·  已暫存 {staged}  ·  額外路徑 {extra}"
        ),
    };
    let mut body = div().flex().flex_col().min_w_0().gap_1().text_size(theme.ui_text(12.))
        .debug_selector(|| "repair_report".into())
        .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
        .child(div().text_color(theme.colors.foreground.secondary).child(lang.text(
            "Snapshot since the request. Open the current diff and review before continuing manually.",
            "比對請求前後的 Git 快照。請檢查目前差異，再決定是否手動繼續。",
        )));
    let warn = |message: String| {
        div()
            .text_color(theme.colors.status.warning.foreground)
            .child(message)
    };
    if !report.tracked_verified {
        body = body.child(warn(
            lang.text(
                "Incomplete tracked-file data. Staging and extra changes are unverified.",
                "已追蹤檔案資料不足，無法確認全部暫存與額外異動。",
            )
            .into(),
        ));
    }
    for (id, group, evidence) in [
        (
            "repair_ignored",
            lang.text("Ignored files", "忽略檔案"),
            report.ignored,
        ),
        (
            "repair_untracked",
            lang.text("Untracked files", "未追蹤檔案"),
            report.untracked,
        ),
    ] {
        let notice = match evidence {
            RepairEvidence::Unchanged => continue,
            RepairEvidence::Changed => lang.text(
                "group changed, individual edits may be unknown",
                "整體內容有變，可能無法逐檔判定",
            ),
            RepairEvidence::Unknown => lang.text("cannot verify", "無法確認是否變更"),
        };
        body = body.child(warn(format!("{group} · {notice}")).debug_selector(move || id.into()));
    }
    let rows = report.files.len();
    let list = gpui::uniform_list(
        "repair_review_files",
        rows,
        cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
            range
                .filter_map(|index| {
                    let file = report.files.get(index)?;
                    let label = file_label(file, report.tracked_verified, lang);
                    let mut row = div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .h(theme.ui_text(32.))
                        .debug_selector(move || format!("repair_path_{index}"))
                        .child(
                            div()
                                .id(("repair_file_label", index))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(label.clone())
                                .gitcomet_tooltip(theme, label.into()),
                        );
                    if file.inspectable() {
                        for (area, visible, key, title) in [
                            (
                                DiffArea::Staged,
                                file.staged,
                                "staged",
                                lang.text("Staged", "已暫存"),
                            ),
                            (
                                DiffArea::Unstaged,
                                file.unstaged || file.untracked || file.unmerged,
                                "worktree",
                                if file.unmerged {
                                    lang.text("Conflict", "衝突")
                                } else {
                                    lang.text("Working tree", "工作區")
                                },
                            ),
                        ] {
                            if !visible {
                                continue;
                            }
                            let id = format!("repair_{key}_{index}");
                            let open = Inspect {
                                report: report.clone(),
                                index,
                                area,
                            };
                            row = row.child(
                                components::Button::new(id.clone(), title)
                                    .style(components::ButtonStyle::Outlined)
                                    .on_click(theme, cx, move |view, _, window, cx| {
                                        inspect(view, open.clone(), window, cx)
                                    })
                                    .debug_selector(|| id),
                            );
                        }
                    }
                    Some(row.into_any_element())
                })
                .collect::<Vec<_>>()
        }),
    )
    .h(theme.ui_text(32. * rows.min(5) as f32))
    .min_w_0();
    body.child(list)
}
