//! Local suggestions. No staging is dispatched from here. The user can review
//! individual diffs, then pass a selection to the normal status controls.
use super::*;
use crate::kit::interaction as controls;
use gitcomet_core::domain::{FileStatus, FileStatusKind};
use gitcomet_core::edit_signature::EditSignature;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MAX_FILES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Relation {
    Paired(PathBuf, String),
    Dependencies(PathBuf, &'static str),
    Repeated(EditSignature),
    Docs(PathBuf),
    Folder(PathBuf),
    Partial(PathBuf),
}

impl Relation {
    fn reason(&self, lang: Language) -> &'static str {
        match self {
            Self::Paired(..) => lang.text("Matching source and test names", "來源與測試檔名相符"),
            Self::Dependencies(..) => {
                lang.text("Same package and lockfiles", "同一套件的設定與鎖定檔")
            }
            Self::Repeated(..) => lang.text("Same added and removed lines", "新增與刪除的文字相同"),
            Self::Docs(..) => lang.text("Documentation in one folder", "同一目錄的文件"),
            Self::Folder(..) => lang.text(
                "Same folder only · check each file",
                "僅依目錄分組，請逐檔檢查",
            ),
            Self::Partial(..) => {
                lang.text("Partly staged · review by hunk", "已部分暫存，請逐段檢查")
            }
        }
    }
}

fn package(path: &Path) -> Option<&'static str> {
    Some(match path.file_name()?.to_str()? {
        "Cargo.toml" | "Cargo.lock" => "cargo",
        "package.json" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" | "bun.lock" => {
            "node"
        }
        "pyproject.toml" | "poetry.lock" | "uv.lock" => "python",
        "go.mod" | "go.sum" => "go",
        "Gemfile" | "Gemfile.lock" => "ruby",
        _ => return None,
    })
}

/// A test fixture must have a matching source in the same logical module.
/// Do not merge common stems like index.rs across sibling packages.
fn topic(path: &Path) -> Option<((PathBuf, String), bool)> {
    let stem = path.file_stem()?.to_str()?;
    let stripped = ["_test", ".test", ".spec", "_spec", "Tests", "Test", "Spec"]
        .iter()
        .find_map(|suffix| stem.strip_suffix(*suffix))
        .or_else(|| stem.strip_prefix("test_"));
    let mut test = stripped.is_some();
    let mut scope = PathBuf::new();
    for part in path.parent()? {
        match part.to_str() {
            Some("src" | "main") => (),
            Some("test" | "tests" | "__tests__") => test = true,
            _ => scope.push(part),
        }
    }
    let name = stripped.unwrap_or(stem);
    (!name.is_empty()).then(|| ((scope, name.to_owned()), test))
}

fn suggestions<'a>(
    unstaged: &'a [FileStatus],
    staged: &[FileStatus],
    signature: impl Fn(&Path) -> Option<EditSignature>,
) -> Vec<(Relation, Vec<&'a FileStatus>)> {
    if unstaged.len() > MAX_FILES
        || staged.len() > MAX_FILES
        || unstaged
            .iter()
            .chain(staged)
            .any(|f| f.conflict.is_some() || f.kind == FileStatusKind::Conflicted)
    {
        return Vec::new();
    }
    let partial = staged.iter().map(|f| &f.path).collect::<FxHashSet<_>>();
    let mut groups = BTreeMap::<Relation, Vec<&FileStatus>>::new();
    let mut topics = BTreeMap::new();
    let mut edits = BTreeMap::new();
    let mut remaining = Vec::new();
    for file in unstaged {
        let folder = file.path.parent().unwrap_or(Path::new("")).to_owned();
        let path = &file.path;
        let relation = if partial.contains(path) {
            Relation::Partial(path.clone())
        } else if let Some(manager) = package(path) {
            Relation::Dependencies(folder, manager)
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("rst"))
            || path.starts_with("docs")
        {
            Relation::Docs(folder)
        } else {
            let topic = topic(path);
            if let Some((key, test)) = &topic {
                *topics.entry(key.clone()).or_insert(0u8) |= if *test { 1 } else { 2 };
            }
            let edit = signature(path);
            if let Some(edit) = edit {
                *edits.entry(edit).or_insert(0usize) += 1;
            }
            remaining.push((file, folder, topic, edit));
            continue;
        };
        groups.entry(relation).or_default().push(file);
    }
    // Form source/test pairs before grouping repeated edits. An edit shared
    // only with a file already paired is not evidence for a second group.
    let mut loose = Vec::new();
    for (file, folder, topic, edit) in remaining {
        if let Some(((scope, name), _)) = topic.filter(|(key, _)| topics[key] == 3) {
            if let Some(edit) = edit {
                *edits.get_mut(&edit).unwrap() -= 1;
            }
            groups
                .entry(Relation::Paired(scope, name))
                .or_default()
                .push(file);
        } else {
            loose.push((file, folder, edit));
        }
    }
    for (file, folder, edit) in loose {
        let relation = match edit {
            Some(edit) if edits[&edit] > 1 => Relation::Repeated(edit),
            _ => Relation::Folder(folder),
        };
        groups.entry(relation).or_default().push(file);
    }
    for group in groups.values_mut() {
        group.sort_by(|a, b| a.path.cmp(&b.path));
    }
    groups.into_iter().collect()
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Stamp {
    repo: RepoId,
    lifetime: u64,
    status: u64,
    stats: u64,
    split: bool,
}

impl DetailsPaneView {
    fn split_stamp(&self) -> Option<Stamp> {
        let repo = self.active_repo()?;
        if repo.is_bare()
            || repo.has_unstaged_conflicts
            || repo.worktree_status_is_loading()
            || repo.staged_status_is_loading()
            || repo.local_actions_in_flight > 0
            || repo.staged_status_entries()?.len() > MAX_FILES
            || !(1..=MAX_FILES).contains(&repo.worktree_status_entries()?.len())
        {
            return None;
        }
        Some(Stamp {
            repo: repo.id,
            lifetime: repo.lifetime(),
            status: repo.status_cache_rev(),
            stats: repo.unstaged_line_stats_rev,
            split: self.change_tracking_view == ChangeTrackingView::SplitUntracked,
        })
    }

    fn choose_split_paths(
        &mut self,
        stamp: Stamp,
        section: StatusSection,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.split_stamp() != Some(stamp) || paths.is_empty() {
            return;
        }
        let Some(repo) = self.active_repo() else {
            return;
        };
        let staged = repo.staged_status_entries().unwrap_or_default();
        let order = self.status_display_order_paths(repo.id, section);
        let order_rev = self.status_anchor_order_rev(repo, section);
        let wanted: FxHashSet<_> = paths.iter().collect();
        if staged.iter().any(|f| wanted.contains(&f.path)) {
            return;
        }
        let chosen: Vec<_> = order
            .iter()
            .filter(|p| wanted.contains(p))
            .cloned()
            .collect();
        if chosen.len() != paths.len() {
            return;
        }
        let mut selection = StatusMultiSelection::default();
        selection.select_all(section, chosen, order_rev);
        // A subset starts at a different position in the full display order.
        selection.unstaged_anchor_index = selection
            .unstaged_anchor
            .as_ref()
            .and_then(|path| order.iter().position(|p| p == path));
        self.status_multi_selection.insert(stamp.repo, selection);
        self.commit_split_page = None;
        self.focus_status_section(section, window, cx);
        cx.notify();
    }

    pub(super) fn commit_split_view(&self, cx: &mut gpui::Context<Self>) -> Option<AnyElement> {
        let stamp = self.split_stamp()?;
        let repo = self.active_repo()?;
        let theme = self.theme;
        let lang = Language::current(cx);
        let files = repo.worktree_status_entries()?;
        let key = (stamp.repo, stamp.lifetime);
        let page = self.commit_split_page.filter(|(r, _)| *r == key);
        let selected = repo.diff_state.diff.ready().filter(|diff| {
            repo.diff_state.diff_target.as_ref() == Some(&diff.target) && diff.lines.len() <= 25_000
        });
        let hunk_count = |path: &Path| {
            selected
            .filter(|diff| matches!(&diff.target, DiffTarget::WorkingTree { path: p, area: DiffArea::Unstaged, worktree: None, .. } if p == path))
            .map(|diff| diff.lines.iter().filter(|l| l.kind == gitcomet_core::domain::DiffLineKind::Hunk).count())
            .unwrap_or(0)
        };
        let Some((_, index)) = page else {
            if files.len() == 1 && hunk_count(&files[0].path) < 2 {
                return None;
            }
            return Some(
                components::Button::new(
                    "commit_split_show",
                    lang.text("Suggest a commit split…", "建議如何拆分提交…"),
                )
                .style(components::ButtonStyle::Subtle)
                .on_click(theme, cx, move |this, _, _, cx| {
                    if this
                        .split_stamp()
                        .is_some_and(|s| (s.repo, s.lifetime) == key)
                    {
                        this.commit_split_page = Some((key, 0));
                        cx.notify();
                    }
                })
                .debug_selector(|| "commit_split_show".into())
                .into_any_element(),
            );
        };
        let stats = repo.line_stats_for_area(DiffArea::Unstaged);
        let groups = suggestions(files, repo.staged_status_entries()?, |path| {
            stats?.get(path)?.edit
        });
        if groups.is_empty() {
            return None;
        }
        let count = groups.len();
        let index = index.min(count - 1);
        let (why, group) = &groups[index];
        let mut controls = div().flex().items_center().gap_1().child(
            div().flex_1().min_w(px(0.)).truncate().child(format!(
                "{} {}/{}",
                lang.text("Group", "分組"),
                index + 1,
                count
            )),
        );
        for (id, label, target) in [
            ("commit_split_prev", "‹", Some(index.saturating_sub(1))),
            ("commit_split_next", "›", Some((index + 1).min(count - 1))),
            ("commit_split_close", lang.text("Close", "關閉"), None),
        ] {
            controls = controls.child(
                components::Button::new(id, label)
                    .style(components::ButtonStyle::Subtle)
                    .disabled(target == Some(index))
                    .on_click(theme, cx, move |this, _, _, cx| {
                        if this.split_stamp() == Some(stamp) {
                            this.commit_split_page = target.map(|i| (key, i));
                            cx.notify();
                        }
                    })
                    .debug_selector(move || id.into()),
            );
        }
        let mut list = div()
            .id(("commit_split_files", index))
            .overflow_y_scroll()
            .max_h(px(110.))
            .min_h(px(0.));
        for (i, file) in group.iter().enumerate() {
            let path = file.path.clone();
            let name = path.display().to_string();
            let hunks = hunk_count(&path);
            let label = if hunks > 1 {
                format!("{hunks} {} · {name}", lang.text("hunks", "段"))
            } else {
                name.clone()
            };
            list = list.child(
                div()
                    .id(("commit_split_file", i))
                    .px_1()
                    .py_0p5()
                    .truncate()
                    .control_interaction(
                        controls::InteractionStyle::new(theme),
                        controls::InteractionState::default(),
                    )
                    .debug_selector(move || format!("commit_split_file_{i}"))
                    .child(label)
                    .gitcomet_tooltip(theme, name.into())
                    .on_activate(
                        false,
                        controls::ControlActivation::Action,
                        cx.listener(move |this, _, _, cx| {
                            if this.split_stamp() == Some(stamp) {
                                this.clear_status_multi_selection(stamp.repo);
                                this.store.dispatch(Msg::SelectDiff {
                                    repo_id: stamp.repo,
                                    target: DiffTarget::working_tree(
                                        path.clone(),
                                        DiffArea::Unstaged,
                                    ),
                                });
                                cx.notify();
                            }
                        }),
                    ),
            );
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .min_h(px(0.))
            .px_2()
            .pb_1()
            .text_size(theme.ui_text(12.))
            .border_b_1()
            .border_color(theme.colors.stroke.subtle)
            .child(controls)
            .child(why.reason(lang))
            .child(list);
        if !matches!(why, Relation::Partial(_)) {
            let mut actions = div().flex().gap_1();
            for (id, section, label) in [
                (
                    "commit_split_select",
                    StatusSection::CombinedUnstaged,
                    lang.text("Select", "選取本組"),
                ),
                (
                    "commit_split_tracked",
                    StatusSection::Unstaged,
                    lang.text("Tracked", "已追蹤"),
                ),
                (
                    "commit_split_untracked",
                    StatusSection::Untracked,
                    lang.text("New", "新檔"),
                ),
            ] {
                if (section == StatusSection::CombinedUnstaged) == stamp.split {
                    continue;
                }
                let paths = group
                    .iter()
                    .filter(|f| {
                        !stamp.split
                            || (section == StatusSection::Untracked)
                                == (f.kind == FileStatusKind::Untracked)
                    })
                    .map(|f| f.path.clone())
                    .collect::<Vec<_>>();
                if paths.is_empty() {
                    continue;
                }
                actions = actions.child(
                    components::Button::new(id, format!("{label} ({})", paths.len()))
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, move |this, _, window, cx| {
                            this.choose_split_paths(stamp, section, &paths, window, cx);
                        })
                        .debug_selector(move || id.into()),
                );
            }
            panel = panel.child(actions);
        }
        Some(panel.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<FileStatus> {
        paths
            .iter()
            .map(|p| FileStatus {
                path: PathBuf::from(p),
                kind: FileStatusKind::Modified,
                conflict: None,
            })
            .collect()
    }

    #[test]
    fn commit_split_preserves_roles_and_excludes_partial_files_from_selection() {
        let unstaged = files(&[
            "src/a.ts",
            "tests/a.spec.ts",
            "client/src/a.ts",
            "Cargo.lock",
            "Cargo.toml",
            "manual.md",
            "partial.rs",
            "a/x.rs",
            "b/y.rs",
        ]);
        let staged = files(&["partial.rs"]);
        let mut signature = gitcomet_core::edit_signature::EditSignatureBuilder::default();
        signature.added(b"use api;");
        let edit = signature.finish();
        let groups = suggestions(&unstaged, &staged, |p| {
            if p.ends_with("x.rs") || p.ends_with("y.rs") {
                edit
            } else {
                None
            }
        });
        assert_eq!(groups.len(), 6);
        assert!(matches!(groups[0].0, Relation::Paired(..)));
        assert_eq!(groups[0].1, [&unstaged[0], &unstaged[1]]);
        assert!(matches!(groups[1].0, Relation::Dependencies(..)));
        assert_eq!(groups[1].1.len(), 2);
        assert!(matches!(groups[2].0, Relation::Repeated(..)));
        assert_eq!(groups[2].1.len(), 2);
        assert!(matches!(groups[3].0, Relation::Docs(..)));
        assert_eq!(groups[4].1, [&unstaged[2]]);
        assert!(matches!(groups[5].0, Relation::Partial(..)));
        assert_eq!(groups[5].1, [&unstaged[6]]);
        assert_eq!(
            groups.iter().map(|g| g.1.len()).sum::<usize>(),
            unstaged.len()
        );
        let mut reversed = unstaged.clone();
        reversed.reverse();
        assert_eq!(
            groups,
            suggestions(&reversed, &staged, |p| {
                if p.ends_with("x.rs") || p.ends_with("y.rs") {
                    edit
                } else {
                    None
                }
            })
        );
    }

    #[test]
    fn commit_split_never_groups_conflicted_or_truncated_lists() {
        let mut entries = files(&["a", "b"]);
        entries[0].kind = FileStatusKind::Conflicted;
        assert!(suggestions(&entries, &[], |_| None).is_empty());
        assert!(suggestions(&[], &entries, |_| None).is_empty());
        assert!(suggestions(&vec![entries[1].clone(); MAX_FILES + 1], &[], |_| None).is_empty());
    }
}
