use crate::kit::click::PointerClickExt as _;
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::kit::{Scrollbar, ScrollbarAxis};
use crate::localization::Language;
use crate::theme::AppTheme;
use crate::ui_scale;
use gpui::prelude::*;
use gpui::{
    AnyElement, Entity, FocusHandle, FontWeight, MouseButton, MouseDownEvent, ScrollStrategy,
    SharedString, UniformListScrollHandle, WeakEntity, Window, div, px, uniform_list,
};
use palette::IntoColor;
use std::borrow::Cow;
use std::ops::Range;

use super::commands::Command;
use super::panels::popover::picker_nav::{PickerNavKeys, PickerNavOutcome, handle_picker_nav};
use super::tooltip::GitCometTooltipExt;
use super::{GitCometView, components, restrict_scroll_to_vertical_axis};
use crate::kit::components::Shortcut;
use gitcomet_core::tag_push::TagPushMode;

mod zh_tw;

pub(crate) struct CommandEntry {
    pub(crate) id: &'static str,
    /// Read through [`CommandEntry::label`], which names the product for `{app}`.
    pub(crate) label: &'static str,
    pub(crate) shortcut: Shortcut,
    pub(crate) category: &'static str,
    pub(crate) requires_repo: bool,
    /// Extra search terms, matched after the label so wording the user
    /// remembers still finds a command the label no longer spells out.
    pub(crate) keywords: &'static str,
    /// What the command needs beyond a repository. Unlike `requires_repo`,
    /// which hides the command, an unmet need leaves it listed but disabled.
    pub(crate) needs: Needs,
}

impl CommandEntry {
    /// The source label, naming the product for `{app}`.
    pub(crate) fn label(&self) -> Cow<'static, str> {
        Self::expand_product_name(self.label)
    }

    pub(crate) fn localized_title(&self, language: Language) -> Cow<'static, str> {
        if language == Language::TraditionalChinese
            && let Some(command) = Command::from_id(self.id)
        {
            return Self::expand_product_name(zh_tw::title(command));
        }
        self.label()
    }

    pub(crate) fn localized_category(&self, language: Language) -> &'static str {
        if language == Language::TraditionalChinese && Command::from_id(self.id).is_some() {
            zh_tw::category(self.category)
        } else {
            self.category
        }
    }

    fn expand_product_name(label: &'static str) -> Cow<'static, str> {
        if label.contains("{app}") {
            Cow::Owned(label.replace("{app}", crate::view::product_name()))
        } else {
            Cow::Borrowed(label)
        }
    }
}

/// A precondition a command can be listed without. The palette shows such a
/// command disabled, with the reason as its tooltip, so it stays discoverable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Needs {
    Nothing,
    WorkingTree,
    ExternalEditor,
    Merge,
    /// A rebase, apply, cherry-pick, or revert in progress.
    Sequencer,
    /// A sequencer operation with every conflict resolved.
    SequencerResolved,
    PushWithTags(TagPushMode),
    /// Pull's own reason, from `pull_unavailable_reason`.
    Pull,
    /// Push's own reason, from `PushRequest::unavailable_reason`.
    Push,
    /// A remote whose URL points at a web page.
    RemoteWebPage,
    /// "Check for updates" has a check to run.
    UpdateCheck,
    /// There is a recorded Git operation to undo (or redo) and nothing runs.
    GitUndo,
    GitRedo,
    /// Nothing is staged and every change can be staged and committed.
    StageAllAndCommit,
    MacOs,
    Linux,
    /// Git can run `git lfs`.
    GitLfsTool,
    /// Git can run `git lfs` and the repository uses it.
    GitLfsRepo,
    /// Git can run `git annex` and the repository uses git-annex.
    GitAnnexRepo,
    /// As `GitAnnexRepo`, and this clone has run `git annex init`.
    GitAnnexInitialized,
    /// As `GitAnnexInitialized`, on an adjusted branch.
    GitAnnexAdjusted,
}

/// The app state commands are enabled against, taken from the root view.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct PaletteContext {
    pub(crate) has_active_repo: bool,
    pub(crate) is_bare: bool,
    pub(crate) external_editor: bool,
    pub(crate) merging: bool,
    pub(crate) sequencer: bool,
    /// A sequencer command is running, so Continue/Abort would be refused.
    pub(crate) sequencer_busy: bool,
    pub(crate) unresolved_conflicts: bool,
    /// Why each tag-push mode is unavailable, indexed by `TagPushMode::index`.
    /// Computed by the push menu's own logic so the two cannot disagree.
    pub(crate) push_with_tags_unavailable: [Option<&'static str>; 2],
    /// Why Pull is unavailable, from `pull_unavailable_reason` like its button.
    pub(crate) pull_unavailable: Option<&'static str>,
    /// Why Push is unavailable, from `PushRequest::unavailable_reason` like its button.
    pub(crate) push_unavailable: Option<&'static str>,
    /// Why no remote can be opened in a browser, from `remote_web_request`.
    pub(crate) remote_web_page_unavailable: Option<&'static str>,
    /// Git cannot run `git lfs`.
    pub(crate) git_lfs_missing: bool,
    /// The active repository tracks or stores Git LFS files.
    pub(crate) repo_uses_lfs: bool,
    /// Git cannot run `git annex`.
    pub(crate) git_annex_missing: bool,
    pub(crate) repo_uses_annex: bool,
    pub(crate) annex_initialized: bool,
    pub(crate) annex_adjusted: bool,
    /// "Check for updates" has a check to run, as the menus decide.
    pub(crate) update_check: bool,
    /// Why Undo / Redo cannot run, as the toolbar buttons say.
    pub(crate) git_undo_unavailable: Option<&'static str>,
    pub(crate) git_redo_unavailable: Option<&'static str>,
    /// Why "Stage All and Commit" cannot run, as the commit form decides.
    pub(crate) stage_all_commit_unavailable: Option<&'static str>,
}

const GIT_LFS_MISSING: &str = "Install Git LFS where Git can find it first";

/// Why a command with `needs` cannot run under `ctx`, or `None` when it can.
pub(crate) fn unavailable_reason(needs: Needs, ctx: &PaletteContext) -> Option<&'static str> {
    const NOT_SEQUENCING: &str =
        "Only available while a rebase, cherry-pick, or revert is in progress";
    // Same wording as the action bar's disabled Continue/Abort.
    const SEQUENCER_BUSY: &str = "Wait for the running Git operation to finish";
    match needs {
        Needs::Nothing => None,
        Needs::WorkingTree => ctx
            .is_bare
            .then_some(gitcomet_core::domain::WORKING_TREE_REQUIRED_MESSAGE),
        Needs::ExternalEditor => {
            (!ctx.external_editor).then_some("Choose an external code editor in Settings first")
        }
        Needs::Merge => (!ctx.merging).then_some("Only available while a merge is in progress"),
        Needs::Sequencer => {
            if !ctx.sequencer {
                Some(NOT_SEQUENCING)
            } else if ctx.sequencer_busy {
                Some(SEQUENCER_BUSY)
            } else {
                None
            }
        }
        Needs::SequencerResolved => {
            if !ctx.sequencer {
                Some(NOT_SEQUENCING)
            } else if ctx.sequencer_busy {
                Some(SEQUENCER_BUSY)
            } else if ctx.unresolved_conflicts {
                // Same wording as the action bar's Continue button.
                Some("Resolve all conflicts before continuing")
            } else {
                None
            }
        }
        Needs::PushWithTags(mode) => ctx.push_with_tags_unavailable[mode.index()],
        Needs::Pull => ctx.pull_unavailable,
        Needs::Push => ctx.push_unavailable,
        Needs::RemoteWebPage => ctx.remote_web_page_unavailable,
        Needs::UpdateCheck => (!ctx.update_check).then_some("Update checks are not available here"),
        Needs::GitUndo => ctx.git_undo_unavailable,
        Needs::GitRedo => ctx.git_redo_unavailable,
        Needs::StageAllAndCommit => ctx.stage_all_commit_unavailable,
        Needs::MacOs => (!cfg!(target_os = "macos")).then_some("Only available on macOS"),
        Needs::Linux => (!cfg!(any(target_os = "linux", target_os = "freebsd")))
            .then_some("Only available on Linux"),
        Needs::GitLfsTool => ctx.git_lfs_missing.then_some(GIT_LFS_MISSING),
        Needs::GitAnnexRepo | Needs::GitAnnexInitialized | Needs::GitAnnexAdjusted => {
            if ctx.git_annex_missing {
                Some("Install git-annex where Git can find it first")
            } else if !ctx.repo_uses_annex {
                Some("This repository does not use git-annex")
            } else if needs != Needs::GitAnnexRepo && !ctx.annex_initialized {
                Some("Initialize git-annex in this clone first")
            } else if needs == Needs::GitAnnexAdjusted && !ctx.annex_adjusted {
                Some("Only available on a git-annex adjusted branch")
            } else {
                None
            }
        }
        Needs::GitLfsRepo => {
            if ctx.git_lfs_missing {
                Some(GIT_LFS_MISSING)
            } else {
                (!ctx.repo_uses_lfs).then_some("This repository does not use Git LFS")
            }
        }
    }
}

pub(crate) fn command_unavailable_reason(
    command: &CommandEntry,
    ctx: &PaletteContext,
) -> Option<&'static str> {
    if ctx.is_bare
        && Command::from_id(command.id).is_some_and(|command| {
            command.repository_requirement()
                == gitcomet_core::domain::RepositoryRequirement::WorkingTree
        })
    {
        return Some(gitcomet_core::domain::WORKING_TREE_REQUIRED_MESSAGE);
    }
    unavailable_reason(command.needs, ctx)
}

pub(super) fn localized_unavailable_reason(
    reason: &'static str,
    language: Language,
) -> &'static str {
    if language == Language::TraditionalChinese
        && let Some(translation) = zh_tw::unavailable_reason(reason)
    {
        return translation;
    }
    super::localized_action_reason(reason, language)
}

pub(crate) const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        id: Command::Commit.id(),
        label: "Commit Changes",
        shortcut: Shortcut::Keystrokes("secondary-alt-enter"),
        category: "Commit",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::StageAllAndCommit.id(),
        label: "Stage All and Commit",
        shortcut: Shortcut::None,
        category: "Commit",
        keywords: "stage all changes commit untracked",
        requires_repo: true,
        needs: Needs::StageAllAndCommit,
    },
    CommandEntry {
        id: Command::UndoGitOperation.id(),
        label: "Undo Git Operation",
        // Bound in `command_shortcuts`, away from text editing and the
        // Files explorer's own undo.
        shortcut: Shortcut::Secondary("Z"),
        category: "Commit",
        keywords: "undo revert last commit branch reset",
        requires_repo: true,
        needs: Needs::GitUndo,
    },
    CommandEntry {
        id: Command::RedoGitOperation.id(),
        label: "Redo Git Operation",
        shortcut: Shortcut::Secondary("Shift+Z"),
        category: "Commit",
        keywords: "redo",
        requires_repo: true,
        needs: Needs::GitRedo,
    },
    CommandEntry {
        id: Command::FocusCommitMessage.id(),
        label: "Focus Commit Message",
        // GitKraken's key for the commit message box.
        shortcut: Shortcut::Keystrokes("secondary-shift-m"),
        category: "Commit",
        keywords: "commit message summary write type",
        requires_repo: true,
        needs: Needs::WorkingTree,
    },
    CommandEntry {
        id: Command::StageAll.id(),
        label: "Stage All Changes",
        shortcut: Shortcut::Keystrokes("secondary-alt-s"),
        category: "Working Copy",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::UnstageAll.id(),
        label: "Unstage All Changes",
        shortcut: Shortcut::Keystrokes("secondary-alt-u"),
        category: "Working Copy",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::DiscardAll.id(),
        label: "Discard All Unstaged Changes…",
        shortcut: Shortcut::None,
        category: "Working Copy",
        keywords: "discard all changes reset working tree revert clean",
        requires_repo: true,
        needs: Needs::WorkingTree,
    },
    CommandEntry {
        id: Command::CreateBranch.id(),
        label: "Create Branch",
        shortcut: Shortcut::Keystrokes("secondary-alt-n"),
        category: "Branch",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::CheckoutBranch.id(),
        label: "Checkout Branch",
        shortcut: Shortcut::Keystrokes("secondary-alt-c"),
        category: "Branch",
        // The picker lists remote branches too, and checking one out creates
        // its tracking branch.
        keywords: "checkout remote branch tracking switch",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::DeleteBranch.id(),
        label: "Delete Branch",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::DeleteRemoteBranch.id(),
        label: "Delete Remote Branch…",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "delete remote branch origin push",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::RenameBranch.id(),
        label: "Rename Branch",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::Rebase.id(),
        label: "Rebase Onto",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "rebase onto history rewrite",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::Merge.id(),
        label: "Merge into Current Branch",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "merge branch ref integrate join",
        requires_repo: true,
        needs: Needs::WorkingTree,
    },
    CommandEntry {
        id: Command::BranchStatus.id(),
        label: "Branch Status…",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "base compare merged ahead behind cleanup delete local branches",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::PruneMergedBranches.id(),
        label: "Prune Merged Branches",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "delete cleanup merged local branches",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::AbortMerge.id(),
        label: "Abort Merge",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "cancel merge conflict",
        requires_repo: true,
        needs: Needs::Merge,
    },
    CommandEntry {
        id: Command::ContinueRebase.id(),
        label: "Continue Rebase, Cherry-Pick, or Revert",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "continue resume rebase cherry pick revert apply am sequencer",
        requires_repo: true,
        needs: Needs::SequencerResolved,
    },
    CommandEntry {
        id: Command::AbortRebase.id(),
        label: "Abort Rebase, Cherry-Pick, or Revert",
        shortcut: Shortcut::None,
        category: "Branch",
        keywords: "abort cancel rebase cherry pick revert apply am sequencer",
        requires_repo: true,
        needs: Needs::Sequencer,
    },
    CommandEntry {
        id: Command::Pull.id(),
        label: "Pull",
        shortcut: if cfg!(target_os = "macos") {
            Shortcut::Keystrokes("cmd-alt-down")
        } else {
            Shortcut::None
        },
        category: "Sync",
        keywords: "",
        requires_repo: true,
        needs: Needs::Pull,
    },
    CommandEntry {
        id: Command::Push.id(),
        label: "Push",
        shortcut: if cfg!(target_os = "macos") {
            Shortcut::Keystrokes("cmd-alt-up")
        } else {
            Shortcut::None
        },
        category: "Sync",
        keywords: "",
        requires_repo: true,
        needs: Needs::Push,
    },
    CommandEntry {
        id: Command::ForcePush.id(),
        label: "Force Push",
        shortcut: Shortcut::None,
        category: "Sync",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::PushWithAnnotatedTags.id(),
        label: "Push with Annotated Tags",
        shortcut: Shortcut::None,
        category: "Sync",
        keywords: "push tags follow-tags annotated",
        requires_repo: true,
        needs: Needs::PushWithTags(TagPushMode::FollowAnnotated),
    },
    CommandEntry {
        id: Command::PushWithAllTags.id(),
        label: "Push with All Tags",
        shortcut: Shortcut::None,
        category: "Sync",
        keywords: "push tags all",
        requires_repo: true,
        needs: Needs::PushWithTags(TagPushMode::All),
    },
    CommandEntry {
        id: Command::Stash.id(),
        label: "Stash Changes",
        shortcut: Shortcut::Keystrokes("secondary-shift-s"),
        category: "Stash",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::StashPop.id(),
        label: "Pop Stash",
        shortcut: Shortcut::None,
        category: "Stash",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::StashApply.id(),
        label: "Apply Stash",
        shortcut: Shortcut::None,
        category: "Stash",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::StashDrop.id(),
        label: "Drop Stash",
        shortcut: Shortcut::None,
        category: "Stash",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::OpenRepository.id(),
        label: "Open Repository",
        shortcut: Shortcut::Secondary("O"),
        category: "Repository",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::SwitchRepository.id(),
        label: "Switch Repository",
        shortcut: Shortcut::Platform {
            macos: "Option+Cmd+O",
            other: "Ctrl+Shift+O",
        },
        category: "Repository",
        keywords: "recent reopen",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::CloneRepository.id(),
        label: "Clone Repository",
        shortcut: Shortcut::None,
        category: "Repository",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::InitializeRepository.id(),
        label: crate::menu_labels::INITIALIZE_REPOSITORY,
        shortcut: Shortcut::None,
        category: "Repository",
        keywords: "init new create empty",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::CloseRepoTab.id(),
        label: "Close Repository Tab",
        shortcut: Shortcut::Secondary("W"),
        category: "Repository",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ReloadRepository.id(),
        label: "Reload Repository",
        shortcut: Shortcut::Keystrokes("secondary-r"),
        category: "Repository",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::FetchRef.id(),
        label: "Fetch ref…",
        shortcut: Shortcut::None,
        category: "Repository",
        keywords: "fetch refspec branch tag change",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::FetchAll.id(),
        label: "Fetch All",
        shortcut: Shortcut::Keystrokes("secondary-shift-f"),
        category: "Repository",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ApplyPatch.id(),
        label: crate::menu_labels::APPLY_PATCH,
        shortcut: Shortcut::None,
        category: "Repository",
        keywords: "patch diff apply import",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::OpenInCodeEditor.id(),
        label: crate::menu_labels::OPEN_IN_CODE_EDITOR,
        shortcut: Shortcut::Secondary("Shift+E"),
        category: "Repository",
        keywords: "editor ide vscode external",
        requires_repo: true,
        needs: Needs::ExternalEditor,
    },
    CommandEntry {
        id: Command::OpenExternalTerminal.id(),
        label: "Open in External Terminal",
        shortcut: if cfg!(target_os = "macos") {
            Shortcut::Keystrokes("cmd-alt-t")
        } else {
            Shortcut::None
        },
        category: "Repository",
        keywords: "terminal shell console external",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleSidebar.id(),
        label: "Toggle Sidebar",
        shortcut: Shortcut::Keystrokes("secondary-b"),
        category: "View",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleDetails.id(),
        label: "Toggle Details Pane",
        shortcut: Shortcut::Keystrokes("secondary-alt-b"),
        category: "View",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleDiffView.id(),
        label: "Toggle Diff View (Split/Inline)",
        shortcut: Shortcut::None,
        category: "View",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleDiffWordWrap.id(),
        label: "Toggle Diff Word Wrap",
        shortcut: Shortcut::None,
        category: "View",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleLineNumbers.id(),
        label: "Toggle Diff Line Numbers",
        shortcut: Shortcut::None,
        category: "View",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleWhitespaceChars.id(),
        label: "Toggle Whitespace Characters",
        shortcut: Shortcut::None,
        category: "View",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleTerminal.id(),
        label: "Toggle Terminal",
        shortcut: Shortcut::Keystrokes("secondary-j"),
        category: "View",
        keywords: "terminal shell console show hide panel",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::PreviousRepoTab.id(),
        label: "Previous Repository Tab",
        shortcut: Shortcut::Platform {
            macos: "Cmd+Shift+[",
            other: "Ctrl+Shift+Tab",
        },
        category: "Navigation",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::NextRepoTab.id(),
        label: "Next Repository Tab",
        shortcut: Shortcut::Platform {
            macos: "Cmd+Shift+]",
            other: "Ctrl+Tab",
        },
        category: "Navigation",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::LocateFileInExplorer.id(),
        label: crate::menu_labels::OPEN_IN_FILE_EXPLORER,
        shortcut: Shortcut::Secondary("Shift+L"),
        category: "Navigation",
        keywords: "show locate reveal find sidebar tree folder current",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::RevealCommit.id(),
        label: "Go to",
        shortcut: Shortcut::Secondary("G"),
        category: "Navigation",
        // "reveal commit" keeps the previous label findable.
        keywords: "reveal commit sha hash jump find locate revision branch tag head",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::SearchCommits.id(),
        label: "Search Commits",
        shortcut: Shortcut::None,
        category: "Navigation",
        keywords: "find commit history message author sha graph",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::OpenActiveViewSearch.id(),
        label: "Search in Current View",
        shortcut: Shortcut::Secondary("F"),
        category: "Navigation",
        keywords: "find commit history sha diff file",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::Back.id(),
        label: "Navigate Back",
        shortcut: Shortcut::Alt("Left"),
        category: "Navigation",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::Forward.id(),
        label: "Navigate Forward",
        shortcut: Shortcut::Alt("Right"),
        category: "Navigation",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::CreateTag.id(),
        label: "Create Tag",
        shortcut: Shortcut::None,
        category: "Tags",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::DeleteTag.id(),
        label: "Delete Tag…",
        shortcut: Shortcut::None,
        category: "Tags",
        keywords: "delete tag remove",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::PruneLocalTags.id(),
        label: "Prune Local Tags",
        shortcut: Shortcut::None,
        category: "Tags",
        keywords: "delete cleanup tags",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::NewWindow.id(),
        label: "New Window",
        shortcut: Shortcut::Secondary("N"),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::OpenWorkspace.id(),
        label: "Open Workspace",
        shortcut: Shortcut::Secondary("Shift+R"),
        category: "Window",
        keywords: "workspace switch window restore saved",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::OpenSettings.id(),
        label: "Open Settings",
        shortcut: Shortcut::Secondary(","),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::Quit.id(),
        label: "Quit {app}",
        shortcut: Shortcut::Secondary("Q"),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::MinimizeWindow.id(),
        label: "Minimize Window",
        shortcut: Shortcut::MacOs("Cmd+M"),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::Hide.id(),
        label: "Hide {app}",
        shortcut: Shortcut::MacOs("Cmd+H"),
        category: "Window",
        keywords: "hide application",
        requires_repo: false,
        needs: Needs::MacOs,
    },
    CommandEntry {
        id: Command::HideOthers.id(),
        label: "Hide Others",
        shortcut: Shortcut::MacOs("Option+Cmd+H"),
        category: "Window",
        keywords: "hide other applications",
        requires_repo: false,
        needs: Needs::MacOs,
    },
    CommandEntry {
        id: Command::ZoomWindow.id(),
        label: "Zoom Window",
        shortcut: Shortcut::None,
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ToggleFullscreen.id(),
        label: "Toggle Full Screen",
        shortcut: Shortcut::Platform {
            macos: "Ctrl+Cmd+F",
            other: "F11",
        },
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::IncreaseUiScale.id(),
        label: "Increase UI Scale",
        shortcut: Shortcut::Secondary("="),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::DecreaseUiScale.id(),
        label: "Decrease UI Scale",
        shortcut: Shortcut::Secondary("-"),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ResetUiScale.id(),
        label: "Reset UI Scale",
        shortcut: Shortcut::Secondary("0"),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::CloseWindow.id(),
        label: "Close Window",
        shortcut: Shortcut::Secondary("Shift+W"),
        category: "Window",
        keywords: "",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::CheckForUpdates.id(),
        label: crate::menu_labels::CHECK_FOR_UPDATES,
        shortcut: Shortcut::None,
        category: "Window",
        keywords: "update upgrade version release",
        requires_repo: false,
        needs: Needs::UpdateCheck,
    },
    CommandEntry {
        id: Command::InstallDesktopIntegration.id(),
        label: "Install Desktop Integration",
        shortcut: Shortcut::None,
        category: "Window",
        keywords: "desktop launcher menu icon linux",
        requires_repo: false,
        needs: Needs::Linux,
    },
    CommandEntry {
        id: Command::AddRemote.id(),
        label: "Add Remote",
        shortcut: Shortcut::None,
        category: "Remotes",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::EditRemoteUrl.id(),
        label: "Edit Remote URL",
        shortcut: Shortcut::None,
        category: "Remotes",
        keywords: "remote url fetch change origin address",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::RemoveRemote.id(),
        label: "Remove Remote…",
        shortcut: Shortcut::None,
        category: "Remotes",
        keywords: "delete remote origin",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::OpenRemoteInBrowser.id(),
        label: crate::menu_labels::OPEN_REMOTE_IN_BROWSER,
        shortcut: Shortcut::Secondary("K"),
        category: "Remotes",
        keywords: "github gitlab bitbucket forge website url view page issues",
        requires_repo: true,
        needs: Needs::RemoteWebPage,
    },
    CommandEntry {
        id: Command::AddSubmodule.id(),
        label: "Add Submodule",
        shortcut: Shortcut::None,
        category: "Submodules",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::UpdateSubmodules.id(),
        label: "Update Submodules",
        shortcut: Shortcut::None,
        category: "Submodules",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::RemoveSubmodule.id(),
        label: "Remove Submodule…",
        shortcut: Shortcut::None,
        category: "Submodules",
        keywords: "delete submodule",
        requires_repo: true,
        needs: Needs::WorkingTree,
    },
    CommandEntry {
        id: Command::AddWorktree.id(),
        label: "Add Worktree",
        shortcut: Shortcut::None,
        category: "Worktrees",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::FinishWorktrees.id(),
        label: "Finish Worktrees…",
        shortcut: Shortcut::None,
        category: "Worktrees",
        keywords: "merge rebase squash cleanup worktree",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    // The removals below open the same picker and confirmation as their
    // section menus; nothing is removed before that confirmation.
    CommandEntry {
        id: Command::RemoveWorktree.id(),
        label: "Remove Worktree…",
        shortcut: Shortcut::None,
        category: "Worktrees",
        keywords: "delete worktree",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::Blame.id(),
        label: "Blame / Annotate",
        shortcut: Shortcut::Alt("B"),
        category: "History",
        keywords: "",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::ShowReflog.id(),
        label: "Show Reflog",
        shortcut: Shortcut::None,
        category: "History",
        keywords: "reflog log restore reset recover",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::FileHistory.id(),
        label: "File History",
        shortcut: Shortcut::Platform {
            macos: "Ctrl+H",
            other: "Ctrl+H",
        },
        category: "History",
        keywords: "file history log commits changes renames",
        requires_repo: true,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::KeyboardShortcuts.id(),
        label: "Keyboard Shortcuts",
        shortcut: Shortcut::Keystrokes("secondary-/"),
        category: "Help",
        keywords: "cheat sheet keybindings hotkeys reference keyboard help",
        requires_repo: false,
        needs: Needs::Nothing,
    },
    CommandEntry {
        id: Command::LfsDownloadAll.id(),
        label: "Download All LFS Content",
        shortcut: Shortcut::None,
        category: "Git LFS",
        keywords: "lfs pull large files smudge",
        requires_repo: true,
        needs: Needs::GitLfsRepo,
    },
    CommandEntry {
        id: Command::LfsFetchAll.id(),
        label: "Fetch LFS Objects for All Refs",
        shortcut: Shortcut::None,
        category: "Git LFS",
        keywords: "lfs fetch large files",
        requires_repo: true,
        needs: Needs::GitLfsRepo,
    },
    CommandEntry {
        id: Command::LfsPrune.id(),
        label: "Prune Old LFS Objects",
        shortcut: Shortcut::None,
        category: "Git LFS",
        keywords: "lfs prune cleanup disk space",
        requires_repo: true,
        needs: Needs::GitLfsRepo,
    },
    CommandEntry {
        id: Command::LfsFsck.id(),
        label: "Check LFS Objects",
        shortcut: Shortcut::None,
        category: "Git LFS",
        keywords: "lfs fsck verify integrity",
        requires_repo: true,
        needs: Needs::GitLfsRepo,
    },
    CommandEntry {
        id: Command::LfsRefreshLocks.id(),
        label: "Refresh LFS Locks",
        shortcut: Shortcut::None,
        category: "Git LFS",
        keywords: "lfs locks lockable",
        requires_repo: true,
        needs: Needs::GitLfsRepo,
    },
    CommandEntry {
        id: Command::LfsInstall.id(),
        label: "Enable Git LFS in This Repository",
        shortcut: Shortcut::None,
        category: "Git LFS",
        keywords: "lfs install setup hooks filters",
        requires_repo: true,
        needs: Needs::GitLfsTool,
    },
    CommandEntry {
        id: Command::AnnexSync.id(),
        label: "Sync with git-annex Remotes",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex sync pull push remotes",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexPull.id(),
        label: "Pull with git-annex",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex pull fetch merge",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexPush.id(),
        label: "Push with git-annex",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex push upload",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexGetAll.id(),
        label: "Get All Annexed Content",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex get download content",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexFsck.id(),
        label: "Check Annexed Content",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex fsck verify integrity",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexAdjustUnlocked.id(),
        label: "Switch to Adjusted Branch (Unlocked)",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex adjust unlock editable",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexLeaveAdjusted.id(),
        label: "Leave git-annex Adjusted Branch",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex adjusted base branch",
        requires_repo: true,
        needs: Needs::GitAnnexAdjusted,
    },
    CommandEntry {
        id: Command::AnnexUnused.id(),
        label: "Find Unused Annexed Content",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex unused dropunused clean old versions disk space",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexWebapp.id(),
        label: "Open git-annex Webapp",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex webapp assistant browser",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexRestage.id(),
        label: "Refresh Annexed Files Left Stale",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex restage refresh index modified interrupted",
        requires_repo: true,
        needs: Needs::GitAnnexInitialized,
    },
    CommandEntry {
        id: Command::AnnexInit.id(),
        label: "Initialize git-annex in This Clone",
        shortcut: Shortcut::None,
        category: "git-annex",
        keywords: "annex init setup",
        requires_repo: true,
        needs: Needs::GitAnnexRepo,
    },
];

/// A palette entry that survived filtering, plus the label byte positions the
/// query matched (for highlighting). Derefs to the entry so callers keep using
/// `cmd.label` / `cmd.id` / `cmd.category` directly.
#[derive(Clone)]
pub(crate) struct CommandMatch {
    pub(crate) entry: &'static CommandEntry,
    display_title: Cow<'static, str>,
    pub(crate) positions: Vec<usize>,
}

impl std::ops::Deref for CommandMatch {
    type Target = CommandEntry;

    fn deref(&self) -> &CommandEntry {
        self.entry
    }
}

/// Source-label aliases and keywords are secondary to the displayed title.
const SOURCE_LABEL_MATCH_PENALTY: i32 = 50_000;
const KEYWORD_MATCH_PENALTY: i32 = 100_000;

#[cfg(test)]
pub(crate) fn filtered_commands(has_active_repo: bool, query: &str) -> Vec<CommandMatch> {
    filtered_commands_with(&[], has_active_repo, query, Language::English)
}

/// The built-in commands followed by `extensions`, filtered and ranked.
fn filtered_commands_with(
    extensions: &'static [CommandEntry],
    has_active_repo: bool,
    query: &str,
    language: Language,
) -> Vec<CommandMatch> {
    let available = COMMANDS
        .iter()
        .chain(extensions)
        .filter(|cmd| !cmd.requires_repo || has_active_repo);

    if query.is_empty() {
        return available
            .map(|entry| CommandMatch {
                entry,
                display_title: entry.localized_title(language),
                positions: Vec::new(),
            })
            .collect();
    }

    let mut out: Vec<_> = available
        .enumerate()
        .filter_map(|(order, entry)| {
            let display_title = entry.localized_title(language);
            let (score, positions, title_len) =
                if let Some((score, positions)) = fuzzy_subsequence_match(&display_title, query) {
                    (score, positions, display_title.len())
                } else {
                    let source_title = entry.label();
                    let title_len = source_title.len();
                    // Aliases use the English ranking tie-breaker. Only a hit in
                    // displayed text can supply a highlight.
                    if source_title != display_title
                        && let Some((score, _)) = fuzzy_subsequence_match(&source_title, query)
                    {
                        (score + SOURCE_LABEL_MATCH_PENALTY, Vec::new(), title_len)
                    } else {
                        let (score, _) = fuzzy_subsequence_match(entry.keywords, query)?;
                        (score + KEYWORD_MATCH_PENALTY, Vec::new(), title_len)
                    }
                };
            Some((
                (score, title_len, order),
                CommandMatch {
                    entry,
                    display_title,
                    positions,
                },
            ))
        })
        .collect();

    out.sort_unstable_by_key(|(key, _)| *key);
    out.into_iter().map(|(_, m)| m).collect()
}

/// Translate a selected command index to its visual list index. The unfiltered
/// palette inserts a header for each category, while search results share one
/// compact "Results" header.
#[cfg(test)]
pub(crate) fn command_list_item_index(
    commands: &[CommandMatch],
    selected_index: usize,
    is_searching: bool,
) -> usize {
    if is_searching {
        return selected_index + 1;
    }

    let mut headers_before = 0usize;
    let mut current_category = None;
    for command in commands.iter().take(selected_index.saturating_add(1)) {
        if current_category != Some(command.category) {
            current_category = Some(command.category);
            headers_before += 1;
        }
    }
    selected_index + headers_before
}

#[derive(Clone, Copy)]
enum PaletteRow {
    Header(&'static str),
    Command(usize),
}

/// Headers take the same space as commands. Move at most one screenful in
/// visual rows, but always cross a header when only one row fits.
fn command_page_step(rows: &[usize], selected: usize, page: usize, up: bool) -> usize {
    let Some(&row) = rows.get(selected) else {
        return 1;
    };
    let distance = if up {
        let first = rows.partition_point(|&r| r < row.saturating_sub(page));
        selected - first
    } else {
        let end = rows.partition_point(|&r| r <= row.saturating_add(page));
        end - selected - 1
    };
    distance.max(1)
}

fn search_placeholder(language: Language) -> &'static str {
    language.text("Search commands…", "搜尋命令…")
}

#[derive(Clone, Copy, PartialEq)]
struct PaletteLayout {
    width: gpui::Pixels,
    top: gpui::Pixels,
    input: gpui::Pixels,
    list: gpui::Pixels,
    footer: gpui::Pixels,
    page_rows: usize,
    compact: bool,
}

impl PaletteLayout {
    fn new(viewport: gpui::Size<gpui::Pixels>, scale: ui_scale::UiScale, rows: usize) -> Self {
        let margin = scale
            .px(12.)
            .min(viewport.height * 0.045)
            .min(viewport.width * 0.05);
        let width = scale
            .px(620.)
            .min((viewport.width - margin * 2.).max(px(1.)));
        let compact = width < scale.ui_text(390.).max(scale.px(390.));
        let row = scale.row_height(36., 36.);
        let input = scale.row_height(48., 48.).min(viewport.height * 0.25);
        // Keep the list still as the selection moves between available and
        // unavailable commands. Reserve wrapping space in text units.
        let lines = if width < scale.ui_text(310.) {
            3.
        } else if width < scale.ui_text(500.) {
            2.
        } else {
            1.
        };
        let max_footer = (viewport.height - margin * 2. - input - row - px(2.)).max(px(0.));
        let footer = (scale.ui_text(15.) * lines + scale.px(8.))
            .max(scale.px(36.))
            .min(max_footer);
        let available = (viewport.height - input - footer - margin - px(2.)).max(px(0.));
        let top = scale
            .px(56.)
            .min(viewport.height * 0.12)
            .min((available - row * 2.).max(margin));
        let room = (available - top).max(px(0.));
        let page_rows = ((room / row).floor() as usize).clamp(1, 10);
        let visible = if rows == 0 { 2 } else { rows };
        let list = (row * visible.min(page_rows) as f32).min(room);
        Self {
            width,
            top,
            input,
            list,
            footer,
            page_rows,
            compact,
        }
    }
}

pub(crate) struct CommandPaletteView {
    pub(crate) query_input: Entity<components::TextInput>,
    pub(crate) restore_focus: Option<FocusHandle>,
    fallback_focus: Option<FocusHandle>,
    root_view: WeakEntity<GitCometView>,
    /// Extension commands, fixed when the window is built.
    extension_commands: &'static [CommandEntry],
    theme: AppTheme,
    context: PaletteContext,
    open: bool,
    query: SharedString,
    matches: Vec<CommandMatch>,
    rows: Vec<PaletteRow>,
    command_row_indices: Vec<usize>,
    selected_index: Option<usize>,
    scroll_handle: UniformListScrollHandle,
    layout: Option<PaletteLayout>,
    _input_subscription: gpui::Subscription,
}

impl CommandPaletteView {
    pub(crate) fn new(
        theme: AppTheme,
        has_active_repo: bool,
        root_view: WeakEntity<GitCometView>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let language = Language::current(cx);
        let query_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: search_placeholder(language).into(),
                    chromeless: true,
                    ..Default::default()
                },
                window,
                cx,
            )
        });
        let input_subscription = cx.observe_in(&query_input, window, |this, input, window, cx| {
            this.handle_input_notification(input, window, cx);
        });
        cx.observe_global::<Language>(Self::refresh_language)
            .detach();

        Self {
            query_input,
            restore_focus: None,
            fallback_focus: None,
            root_view,
            extension_commands: super::extension_host::palette_entries(cx),
            theme,
            context: PaletteContext {
                has_active_repo,
                ..PaletteContext::default()
            },
            open: false,
            query: SharedString::default(),
            matches: Vec::new(),
            rows: Vec::new(),
            command_row_indices: Vec::new(),
            selected_index: None,
            scroll_handle: UniformListScrollHandle::default(),
            layout: None,
            _input_subscription: input_subscription,
        }
    }

    pub(crate) fn set_theme(&mut self, theme: AppTheme, cx: &mut gpui::Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Refresh what commands are enabled against. Only a repository change
    /// alters which commands are listed; the rest only greys rows out.
    pub(crate) fn set_context(&mut self, context: PaletteContext, cx: &mut gpui::Context<Self>) {
        if self.context == context {
            return;
        }
        let relist = self.context.has_active_repo != context.has_active_repo;
        self.context = context;
        if self.open {
            if relist {
                self.rebuild_cached_results(Language::current(cx));
                self.clamp_selection();
            }
            cx.notify();
        }
    }

    /// Why `command` cannot run right now, if it cannot.
    fn unavailable(&self, command: &CommandEntry) -> Option<&'static str> {
        command_unavailable_reason(command, &self.context)
    }

    fn refresh_language(&mut self, cx: &mut gpui::Context<Self>) {
        let language = Language::current(cx);
        self.query_input.update(cx, |input, cx| {
            input.set_placeholder(search_placeholder(language), cx);
        });
        if self.open {
            let selected_command = self
                .selected_index
                .and_then(|index| self.matches.get(index))
                .map(|command| command.id);
            self.rebuild_cached_results(language);
            self.selected_index = selected_command
                .and_then(|id| self.matches.iter().position(|command| command.id == id));
            self.scroll_to_selected();
            cx.notify();
        }
    }

    pub(crate) fn open(
        &mut self,
        restore_focus: Option<FocusHandle>,
        fallback_focus: FocusHandle,
        context: PaletteContext,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.open = true;
        self.layout = None;
        self.restore_focus = restore_focus;
        self.fallback_focus = Some(fallback_focus);
        self.context = context;
        self.query = SharedString::default();
        self.selected_index = None;
        self.rebuild_cached_results(Language::current(cx));
        if !self.rows.is_empty() {
            self.scroll_handle
                .scroll_to_item_strict(0, ScrollStrategy::Top);
        }
        self.query_input
            .update(cx, |input, cx| input.set_text("", cx));
        let focus = self
            .query_input
            .read_with(cx, |input, _| input.focus_handle());
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        let palette_focus = self
            .query_input
            .read_with(cx, |input, _| input.focus_handle());
        let mut restore_focus = self.restore_focus.take();
        if restore_focus.as_ref() == Some(&palette_focus) {
            restore_focus = None;
        }
        let focus = restore_focus.or_else(|| self.fallback_focus.take());
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn rebuild_cached_results(&mut self, language: Language) {
        self.matches = filtered_commands_with(
            self.extension_commands,
            self.context.has_active_repo,
            self.query.as_ref(),
            language,
        );
        self.rows.clear();
        self.command_row_indices.clear();

        if !self.query.is_empty() {
            if !self.matches.is_empty() {
                self.rows
                    .push(PaletteRow::Header(language.text("Results", "搜尋結果")));
            }
            for command_index in 0..self.matches.len() {
                self.command_row_indices.push(self.rows.len());
                self.rows.push(PaletteRow::Command(command_index));
            }
            return;
        }

        let mut current_category = None;
        for (command_index, command) in self.matches.iter().enumerate() {
            let display_category = command.localized_category(language);
            let category = (command.category, display_category);
            if current_category != Some(category) {
                current_category = Some(category);
                self.rows.push(PaletteRow::Header(display_category));
            }
            self.command_row_indices.push(self.rows.len());
            self.rows.push(PaletteRow::Command(command_index));
        }
    }

    fn clamp_selection(&mut self) {
        self.selected_index = match (self.selected_index, self.matches.len()) {
            (_, 0) => None,
            (Some(index), len) => Some(index.min(len - 1)),
            (None, _) => None,
        };
    }

    pub(super) fn selected_row_index(&self) -> Option<usize> {
        self.selected_index
            .and_then(|index| self.command_row_indices.get(index))
            .copied()
    }

    fn scroll_to_selected(&self) {
        if let Some(row_index) = self.selected_row_index() {
            self.scroll_handle
                .scroll_to_item(row_index, ScrollStrategy::Center);
        }
    }

    fn handle_input_notification(
        &mut self,
        input: Entity<components::TextInput>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let keys = input.update(cx, |input, _| PickerNavKeys::take(input));

        if !self.open {
            return;
        }
        if keys.escape {
            self.close_and_notify_root(None, window, cx);
            return;
        }

        let query_changed =
            input.read_with(cx, |input, _| input.text().trim() != self.query.as_ref());

        // TextInput also notifies for cursor blinking, selection movement, and
        // focus bookkeeping. Those notifications do not affect palette state.
        if !query_changed && keys == PickerNavKeys::default() {
            return;
        }

        if query_changed {
            self.query = input.read_with(cx, |input, _| {
                SharedString::from(input.text().trim().to_owned())
            });
            self.rebuild_cached_results(Language::current(cx));
            self.selected_index = (!self.matches.is_empty()).then_some(0);
            if !self.rows.is_empty() {
                self.scroll_handle
                    .scroll_to_item_strict(0, ScrollStrategy::Top);
            }
        }

        let page_rows = if (keys.page_up || keys.page_down)
            && let Some(index) = self.selected_index
        {
            command_page_step(
                &self.command_row_indices,
                index,
                self.layout.map_or(10, |layout| layout.page_rows),
                keys.page_up,
            )
        } else {
            1
        };
        let outcome = handle_picker_nav(
            &keys,
            &mut self.selected_index,
            self.matches.len(),
            page_rows,
        );
        if matches!(outcome, PickerNavOutcome::Navigated) {
            self.scroll_to_selected();
            cx.notify();
            return;
        }

        if matches!(outcome, PickerNavOutcome::Enter) {
            // A selected but disabled command does nothing — falling through to
            // another match would run something the user did not pick.
            let command = match self.selected_index {
                Some(index) => self.matches.get(index),
                None => self
                    .matches
                    .iter()
                    .find(|command| self.unavailable(command).is_none()),
            }
            .filter(|command| self.unavailable(command).is_none())
            .map(|command| SharedString::from(command.id));
            if let Some(command) = command {
                self.close_and_notify_root(Some(command), window, cx);
            } else {
                // Enter can arrive in the same input notification as navigation.
                self.scroll_to_selected();
                cx.notify();
            }
            return;
        }

        cx.notify();
    }

    fn close_and_notify_root(
        &mut self,
        command: Option<SharedString>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.close(window, cx);
        let root_view = self.root_view.clone();
        let _ = root_view.update(cx, |root, root_cx| {
            root.command_palette_did_close(command.as_deref(), window, root_cx);
        });
    }

    fn render_label(
        &self,
        label: &str,
        positions: &[usize],
        color: gpui::Rgba,
        cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let highlight = gpui::HighlightStyle {
            color: Some(self.theme.colors.foreground.emphasis.into_color()),
            font_weight: Some(FontWeight::BOLD),
            ..gpui::HighlightStyle::default()
        };
        let ranges = highlight_ranges(label, positions);
        let focus_range = ranges.first().cloned();
        let mut text = components::TruncatedText::new(label.to_owned(), self.theme.ui_text(14.0))
            .profile(components::TextTruncationProfile::End)
            .text_color(color);
        if let Some(focus_range) = focus_range {
            text = text.focus_range(Some(focus_range));
        }
        if !ranges.is_empty() {
            text = text.highlights(ranges.into_iter().map(|range| (range, highlight)));
        }
        text.render(cx).into_any_element()
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = self.theme;
        let language = Language::current(cx);
        let ui_scale = ui_scale::UiScale::current(cx);
        let scaled_px = crate::ui_scale::scaler(ui_scale);
        let row_height = ui_scale.row_height(36., 36.);
        let selected_background = theme.colors.interaction.selected_background;

        range
            .filter_map(|row_index| {
                let row = *self.rows.get(row_index)?;
                let (element, selected) = match row {
                    PaletteRow::Header(title) => (
                        div()
                            .h(row_height)
                            .w_full()
                            .flex()
                            .items_center()
                            .px(scaled_px(14.0))
                            .text_size(theme.ui_text(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.colors.foreground.secondary)
                            .child(title)
                            .into_any_element(),
                        false,
                    ),
                    PaletteRow::Command(command_index) => {
                        let command = self.matches.get(command_index)?;
                        let command_id: SharedString = command.id.into();
                        let command_id_for_click = command_id.clone();
                        let selected = self.selected_index == Some(command_index);
                        let unavailable = self
                            .unavailable(command)
                            .map(|reason| localized_unavailable_reason(reason, language));
                        let command_row = div()
                            // Without an id gpui never repaints on mouse-move,
                            // so the hover fill below would be computed and
                            // dropped every frame. The tooltip needs it too.
                            .id(("command_palette_row", command_index))
                            .h(row_height)
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(scaled_px(12.0))
                            .px(scaled_px(10.0))
                            .rounded(px(theme.radii.row))
                            .control_interaction(
                                controls::InteractionStyle::list_row(theme),
                                controls::InteractionState::default()
                                    .selected(selected, selected_background)
                                    .disabled(unavailable.is_some()),
                            );
                        let command_row = match unavailable {
                            None => command_row.on_activate(
                                false,
                                controls::ControlActivation::Composite,
                                cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                                    this.close_and_notify_root(
                                        Some(command_id_for_click.clone()),
                                        window,
                                        cx,
                                    );
                                }),
                            ),
                            Some(reason) => command_row
                                .debug_selector(move || {
                                    format!("command_palette_disabled_{command_id}")
                                })
                                .gitcomet_tooltip(theme, reason.into()),
                        };

                        let label_color = if selected {
                            theme.colors.interaction.selected_foreground
                        } else if unavailable.is_some() {
                            theme.colors.foreground.secondary
                        } else {
                            theme.colors.foreground.primary
                        };
                        let display_label =
                            if self.context.is_bare && command.id == Command::AnnexGetAll.id() {
                                Cow::Owned(format!(
                                    "{}{}",
                                    command.display_title,
                                    language.text(" (all versions)", "（所有版本）")
                                ))
                            } else {
                                Cow::Borrowed(command.display_title.as_ref())
                            };
                        let label = div()
                            .when(selected, |label| {
                                label.debug_selector(|| "command_palette_selected_label".into())
                            })
                            .flex()
                            .items_center()
                            .gap(scaled_px(4.0))
                            .overflow_hidden()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(self.render_label(
                                &display_label,
                                &command.positions,
                                label_color,
                                cx,
                            ));

                        let mut content = command_row.child(label);
                        if unavailable.is_some() {
                            content = content.child(
                                div()
                                    .flex_none()
                                    .when(selected, |icon| {
                                        icon.debug_selector(|| {
                                            "command_palette_unavailable_icon".into()
                                        })
                                    })
                                    .child(super::svg_icon(
                                        "icons/circle_alert.svg",
                                        label_color,
                                        scaled_px(14.),
                                    )),
                            );
                        }
                        if unavailable.is_none()
                            && !self.layout.is_some_and(|layout| layout.compact)
                            && let Some(shortcut_text) = command.shortcut.label()
                        {
                            content = content.child(components::shortcut_keys(
                                &shortcut_text,
                                theme,
                                ui_scale,
                            ));
                        }

                        (content.into_any_element(), selected)
                    }
                };
                Some(
                    div()
                        .relative()
                        .h(row_height)
                        .w_full()
                        .when(selected, |row| {
                            row.rounded_tr(px(theme.radii.row))
                                .rounded_br(px(theme.radii.row))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(scaled_px(3.0))
                                        .rounded_tr(px(theme.radii.row))
                                        .rounded_br(px(theme.radii.row))
                                        .bg(theme.colors.accent.foreground),
                                )
                        })
                        .px(scaled_px(6.0))
                        .child(element)
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl CommandPaletteView {
    fn footer(
        &self,
        layout: PaletteLayout,
        scale: ui_scale::UiScale,
        language: Language,
    ) -> gpui::Div {
        let theme = self.theme;
        let selected = self
            .selected_index
            .and_then(|index| self.matches.get(index));
        let footer = div()
            .debug_selector(|| "command_palette_footer".into())
            .w_full()
            .h(layout.footer)
            .flex()
            .items_center()
            .gap(scale.px(12.))
            .px(scale.px(14.))
            .border_t_1()
            .border_color(theme.colors.stroke.subtle)
            .text_size(theme.ui_text(12.))
            .text_color(theme.colors.foreground.secondary);
        if let Some(reason) = selected.and_then(|cmd| self.unavailable(cmd)) {
            let reason = localized_unavailable_reason(reason, language);
            return footer.child(
                div()
                    .debug_selector(|| "command_palette_unavailable_reason".into())
                    .w_full()
                    .min_w(px(0.))
                    .whitespace_normal()
                    .line_height(scale.ui_text(15.))
                    .child(reason),
            );
        }
        if self.matches.is_empty() {
            return footer.child(language.text("Try a different keyword", "試試其他關鍵字"));
        }
        if layout.compact {
            if let Some(shortcut) = selected.and_then(|cmd| cmd.shortcut.label()) {
                return footer.child(components::shortcut_keys(&shortcut, theme, scale));
            }
            return footer.child(language.text("↑ ↓  Move     ↵  Run", "↑ ↓  移動     ↵  執行"));
        }
        let hint = |key: &str, action: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(scale.px(5.))
                .child(components::shortcut_keys(key, theme, scale))
                .child(action)
        };
        footer
            .child(hint("↑ ↓", language.text("Move", "移動")))
            .child(hint("Enter", language.text("Run", "執行")))
            .child(div().flex_1())
            .child(hint("Esc", language.text("Close", "關閉")))
    }
}

impl Render for CommandPaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }

        let theme = self.theme;
        let ui_scale = ui_scale::UiScale::current(cx);
        let scaled_px = crate::ui_scale::scaler(ui_scale);
        let layout = PaletteLayout::new(window.viewport_size(), ui_scale, self.rows.len());
        let language = Language::current(cx);
        if self.layout.replace(layout) != Some(layout) {
            self.scroll_to_selected();
        }
        let list_height = layout.list;
        let count = match self.selected_index {
            Some(index) => format!("{} / {}", index + 1, self.matches.len()),
            None => self.matches.len().to_string(),
        };

        let list_body = if self.rows.is_empty() {
            div()
                .h(list_height)
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .px(scaled_px(12.0))
                .text_size(theme.ui_text(14.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("No matching commands", "沒有符合的命令"))
                .into_any_element()
        } else {
            let scrollbar_gutter =
                Scrollbar::visible_gutter(self.scroll_handle.clone(), ScrollbarAxis::Vertical);
            let list = uniform_list(
                "command_palette_list",
                self.rows.len(),
                cx.processor(Self::render_rows),
            )
            .h(list_height)
            .pr(scrollbar_gutter)
            .track_scroll(&self.scroll_handle);
            let list = restrict_scroll_to_vertical_axis(list);
            let scrollbar = Scrollbar::new("command_palette_scrollbar", self.scroll_handle.clone())
                .render(theme);
            div()
                .id("command_palette_list_container")
                .debug_selector(|| "command_palette_results".into())
                .relative()
                .w_full()
                .h(list_height)
                .min_w(px(0.0))
                .child(list)
                .child(scrollbar)
                .into_any_element()
        };

        let palette_body = components::modal_surface(theme)
            .debug_selector(|| "command_palette_surface".into())
            .child(
                div()
                    .w_full()
                    .h(layout.input)
                    .flex()
                    .items_center()
                    .px(scaled_px(14.0))
                    .border_b_1()
                    .border_color(theme.colors.stroke.subtle)
                    .gap(scaled_px(8.))
                    .child(div().min_w(px(0.)).flex_1().child(self.query_input.clone()))
                    .child(
                        div()
                            .debug_selector(|| "command_palette_count".into())
                            .flex_none()
                            .text_size(theme.ui_text(12.))
                            .text_color(theme.colors.foreground.secondary)
                            .child(count),
                    ),
            )
            .child(list_body)
            .child(self.footer(layout, ui_scale, language));

        let scrim = components::modal_scrim(theme)
            .id("command_palette_scrim")
            .on_pointer_click(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_and_notify_root(None, window, cx);
                }),
            );

        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(scrim)
            .child(
                div()
                    .absolute()
                    .top(layout.top)
                    .left_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w(layout.width)
                            .max_w(layout.width)
                            .child(palette_body),
                    ),
            )
            .into_any_element()
    }
}

/// Subsequence match of `query` inside `label`, folding ASCII case.
/// Returns `(score, matched character start offsets in bytes)`; lower scores are better.
/// Contiguous matches beat gapped ones, word-boundary hits beat mid-word hits,
/// and earlier matches beat later ones — so "push" ranks "Push" over
/// "Force Push", and "cb" still finds "Create Branch".
fn fuzzy_subsequence_match(label: &str, query: &str) -> Option<(i32, Vec<usize>)> {
    if query.len() > label.len() {
        return None;
    }
    let mut label_chars = label.char_indices();
    let mut positions = Vec::with_capacity(query.chars().count());
    let mut gaps: i32 = 0;
    let mut boundary_hits: i32 = 0;
    let mut at_boundary = true;
    let mut last_match_end = None;

    for target in query.chars() {
        let (offset, character, boundary) = label_chars.find_map(|(offset, character)| {
            let boundary = at_boundary;
            at_boundary = !character.is_alphanumeric();
            character
                .eq_ignore_ascii_case(&target)
                .then_some((offset, character, boundary))
        })?;

        if last_match_end.is_some_and(|end| offset > end) {
            gaps += 1;
        }
        if boundary {
            boundary_hits += 1;
        }
        positions.push(offset);
        last_match_end = Some(offset + character.len_utf8());
    }

    let first = positions.first().copied().unwrap_or(0) as i32;
    Some((gaps * 100 - boundary_hits * 20 + first, positions))
}

fn highlight_ranges(label: &str, positions: &[usize]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for &start in positions {
        let character = label[start..]
            .chars()
            .next()
            .expect("match positions point to characters in the displayed title");
        let end = start + character.len_utf8();
        match ranges.last_mut() {
            Some(range) if range.end == start => range.end = end,
            _ => ranges.push(start..end),
        }
    }
    ranges
}

#[cfg(test)]
mod tests {

    #[test]
    fn git_annex_commands_explain_each_missing_precondition() {
        let base = PaletteContext {
            has_active_repo: true,
            repo_uses_annex: true,
            annex_initialized: true,
            ..Default::default()
        };
        assert_eq!(unavailable_reason(Needs::GitAnnexInitialized, &base), None);
        assert_eq!(
            unavailable_reason(Needs::GitAnnexAdjusted, &base),
            Some("Only available on a git-annex adjusted branch")
        );
        let uninitialized = PaletteContext {
            annex_initialized: false,
            ..base.clone()
        };
        assert_eq!(
            unavailable_reason(Needs::GitAnnexRepo, &uninitialized),
            None
        );
        assert!(unavailable_reason(Needs::GitAnnexInitialized, &uninitialized).is_some());
        let missing = PaletteContext {
            git_annex_missing: true,
            ..base
        };
        assert!(
            unavailable_reason(Needs::GitAnnexRepo, &missing)
                .unwrap()
                .contains("Install git-annex")
        );
    }

    #[test]
    fn annex_restage_needs_an_initialized_annex() {
        let entry = COMMANDS
            .iter()
            .find(|entry| entry.id == "annex-restage")
            .expect("palette lists the restage command");
        assert!(matches!(entry.needs, Needs::GitAnnexInitialized));
        assert!(entry.requires_repo);
    }

    #[test]
    fn git_lfs_commands_explain_missing_tool_and_unused_repo() {
        let ctx = PaletteContext {
            has_active_repo: true,
            git_lfs_missing: true,
            ..Default::default()
        };
        assert!(
            unavailable_reason(Needs::GitLfsTool, &ctx)
                .unwrap()
                .contains("Install Git LFS")
        );
        let ctx = PaletteContext {
            has_active_repo: true,
            ..Default::default()
        };
        assert_eq!(unavailable_reason(Needs::GitLfsTool, &ctx), None);
        assert_eq!(
            unavailable_reason(Needs::GitLfsRepo, &ctx),
            Some("This repository does not use Git LFS")
        );
        let ctx = PaletteContext {
            repo_uses_lfs: true,
            ..ctx
        };
        assert_eq!(unavailable_reason(Needs::GitLfsRepo, &ctx), None);
    }
    use super::*;

    #[test]
    fn sequencer_commands_are_unavailable_while_one_is_running() {
        let ctx = PaletteContext {
            has_active_repo: true,
            sequencer: true,
            sequencer_busy: true,
            ..PaletteContext::default()
        };

        for needs in [Needs::Sequencer, Needs::SequencerResolved] {
            assert_eq!(
                unavailable_reason(needs, &ctx),
                Some("Wait for the running Git operation to finish"),
                "the action bar disables these; the palette must agree"
            );
        }

        let idle = PaletteContext {
            sequencer_busy: false,
            ..ctx
        };
        assert_eq!(unavailable_reason(Needs::Sequencer, &idle), None);
    }

    #[test]
    fn gitkraken_command_names_find_their_commands() {
        for (query, id) in [
            ("checkout remote", "checkout-branch"),
            ("search commits", "search-commits"),
            ("merge", "merge"),
            ("edit remote url", "edit-remote-url"),
        ] {
            let ids = filtered_commands(true, query)
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>();
            assert!(ids.contains(&id), "{query:?} should find {id}, got {ids:?}");
        }
    }

    #[test]
    fn keyword_matches_find_commands_their_label_no_longer_spells_out() {
        let matches = filtered_commands(true, "recent");

        let ids = matches.iter().map(|m| m.id).collect::<Vec<_>>();
        assert!(
            ids.contains(&"switch-repository"),
            "expected the repository switcher to stay reachable by its old wording, got {ids:?}"
        );
        let switcher = matches
            .iter()
            .find(|m| m.id == "switch-repository")
            .expect("switcher match");
        assert!(
            switcher.positions.is_empty(),
            "keyword hits must not highlight unrelated label bytes"
        );
    }

    #[test]
    fn label_matches_outrank_keyword_matches() {
        let matches = filtered_commands(true, "re");
        let first = matches.first().expect("at least one match");

        assert!(
            !first.positions.is_empty(),
            "expected a label match to lead, got the keyword hit {}",
            first.label
        );
    }

    #[test]
    fn fuzzy_match_finds_subsequences_across_words() {
        let (_, positions) = fuzzy_subsequence_match("Create Branch", "cb").expect("match");
        assert_eq!(positions, vec![0, 7]);
        assert!(fuzzy_subsequence_match("Create Branch", "xq").is_none());
    }

    #[test]
    fn contiguous_matches_rank_above_gapped_ones() {
        let (push_score, _) = fuzzy_subsequence_match("Push", "push").expect("match");
        let (pull_stash_score, _) = fuzzy_subsequence_match("Pull Stash", "push").expect("match");
        assert!(
            push_score < pull_stash_score,
            "exact word must outrank scattered letters ({push_score} vs {pull_stash_score})"
        );
    }

    #[test]
    fn filtered_commands_ranks_prefix_hits_first_and_keeps_positions() {
        let matches = filtered_commands(true, "push");
        let first = matches.first().expect("at least one match");
        assert_eq!(first.label, "Push");
        assert_eq!(first.positions, vec![0, 1, 2, 3]);
        assert!(
            matches.iter().any(|m| m.label == "Force Push"),
            "substring hits elsewhere in the label must still be included"
        );
    }

    #[test]
    fn traditional_chinese_search_highlights_complete_displayed_characters() {
        let matches = filtered_commands_with(&[], true, "合併", Language::TraditionalChinese);
        let first = matches.first().expect("合併至目前分支");
        assert_eq!(first.id, Command::Merge.id());
        assert_eq!(first.positions, [0, 3]);
        let ranges = highlight_ranges(&first.display_title, &first.positions);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], 0..6);
        assert_eq!(&first.display_title[ranges[0].clone()], "合併");

        let (_, positions) =
            fuzzy_subsequence_match("切換 Git 分支", "換G支").expect("mixed match");
        assert_eq!(
            highlight_ranges("切換 Git 分支", &positions),
            [3..6, 7..8, 14..17]
        );
    }

    #[test]
    fn traditional_chinese_search_keeps_english_aliases_and_extension_labels() {
        static EXTENSIONS: &[CommandEntry] = &[CommandEntry {
            id: "extension:custom",
            label: "外掛命令",
            shortcut: Shortcut::None,
            category: "Branch",
            keywords: "",
            requires_repo: false,
            needs: Needs::Nothing,
        }];

        let language = Language::TraditionalChinese;
        for query in ["push", "abort merge", "switch repository"] {
            let localized = filtered_commands_with(EXTENSIONS, true, query, language);
            let english = filtered_commands(true, query);
            assert!(!localized.is_empty());
            assert_eq!(
                localized
                    .iter()
                    .map(|command| command.id)
                    .collect::<Vec<_>>(),
                english.iter().map(|command| command.id).collect::<Vec<_>>(),
            );
            assert!(localized.iter().all(|command| command.positions.is_empty()));
        }
        let matches = filtered_commands_with(EXTENSIONS, true, "外掛", language);
        let extension = matches.first().expect("extension command");
        assert_eq!(extension.id, EXTENSIONS[0].id);
        assert_eq!(extension.display_title, EXTENSIONS[0].label);
        assert_eq!(extension.localized_category(language), "Branch");
    }

    #[test]
    fn filtered_commands_without_query_lists_everything_available() {
        let with_repo = filtered_commands(true, "");
        let without_repo = filtered_commands(false, "");
        assert_eq!(with_repo.len(), COMMANDS.len());
        assert!(without_repo.len() < with_repo.len());
        assert!(with_repo.iter().all(|m| m.positions.is_empty()));
    }

    #[test]
    fn one_row_palette_pages_cross_headers_in_both_directions() {
        let rows = [1, 2, 4, 5, 8, 9, 10];
        assert_eq!(command_page_step(&rows, 1, 1, false), 1);
        assert_eq!(command_page_step(&rows, 2, 1, true), 1);
        assert_eq!(command_page_step(&rows, 0, 3, false), 2);
        assert_eq!(command_page_step(&rows, 4, 4, true), 2);
    }

    #[test]
    fn visual_list_index_accounts_for_grouped_and_search_headers() {
        let grouped = filtered_commands(true, "");
        let branch_index = grouped
            .iter()
            .position(|command| command.id == "create-branch")
            .expect("Create Branch command");
        assert_eq!(
            command_list_item_index(&grouped, branch_index, false),
            branch_index + 3,
            "Commit, Working Copy, and Branch headers precede Create Branch"
        );

        let results = filtered_commands(true, "branch");
        assert_eq!(
            command_list_item_index(&results, 0, true),
            1,
            "search results have one shared header"
        );
    }

    #[test]
    fn locate_file_in_explorer_is_a_repository_command() {
        assert_eq!(
            filtered_commands(true, "open in file explorer")
                .first()
                .map(|command| command.id),
            Some("locate-file-in-explorer")
        );
        // Keep the previous label and common synonyms searchable.
        assert!(
            filtered_commands(true, "show")
                .iter()
                .any(|command| command.id == "locate-file-in-explorer")
        );
        assert!(
            filtered_commands(false, "open in file explorer").is_empty(),
            "there is no file to open without a repository"
        );
    }

    /// The unfiltered palette prints a header each time the category changes,
    /// so a category split across the table shows its header twice. That had
    /// happened to Navigation before this test existed.
    #[test]
    fn every_category_is_one_contiguous_run() {
        let mut seen: Vec<&str> = Vec::new();
        for command in COMMANDS {
            if seen.last() != Some(&command.category) {
                assert!(
                    !seen.contains(&command.category),
                    "{:?} is split: its entries must sit together in COMMANDS",
                    command.category
                );
                seen.push(command.category);
            }
        }
    }

    #[test]
    fn unavailable_reasons_follow_the_state_they_depend_on() {
        let ctx = PaletteContext {
            has_active_repo: true,
            ..PaletteContext::default()
        };
        assert_eq!(unavailable_reason(Needs::Nothing, &ctx), None);
        for (needs, met) in [
            (
                Needs::ExternalEditor,
                PaletteContext {
                    external_editor: true,
                    ..ctx.clone()
                },
            ),
            (
                Needs::Merge,
                PaletteContext {
                    merging: true,
                    ..ctx.clone()
                },
            ),
            (
                Needs::Sequencer,
                PaletteContext {
                    sequencer: true,
                    ..ctx.clone()
                },
            ),
            (
                Needs::UpdateCheck,
                PaletteContext {
                    update_check: true,
                    ..ctx.clone()
                },
            ),
        ] {
            assert!(
                unavailable_reason(needs, &ctx).is_some(),
                "{needs:?} should be disabled without its state"
            );
            assert_eq!(
                unavailable_reason(needs, &met),
                None,
                "{needs:?} should be enabled once its state holds"
            );
        }
    }

    /// Continue has a second way to be unavailable, mirroring the action bar.
    #[test]
    fn continue_stays_disabled_while_conflicts_remain() {
        let sequencing = PaletteContext {
            sequencer: true,
            ..PaletteContext::default()
        };
        assert_eq!(
            unavailable_reason(Needs::SequencerResolved, &sequencing),
            None
        );
        assert_eq!(
            unavailable_reason(
                Needs::SequencerResolved,
                &PaletteContext {
                    unresolved_conflicts: true,
                    ..sequencing
                }
            ),
            Some("Resolve all conflicts before continuing")
        );
        assert!(unavailable_reason(Needs::SequencerResolved, &PaletteContext::default()).is_some());
    }

    #[test]
    fn each_tag_push_mode_has_its_own_availability() {
        let mut ctx = PaletteContext::default();
        ctx.push_with_tags_unavailable[TagPushMode::All.index()] = Some("no remote");
        assert_eq!(
            unavailable_reason(Needs::PushWithTags(TagPushMode::All), &ctx),
            Some("no remote")
        );
        assert_eq!(
            unavailable_reason(Needs::PushWithTags(TagPushMode::FollowAnnotated), &ctx),
            None
        );
    }

    /// Asked for explicitly: platform-only commands are listed everywhere and
    /// greyed out where they cannot run, not hidden.
    #[test]
    fn platform_commands_are_listed_everywhere_and_disabled_elsewhere() {
        let ctx = PaletteContext::default();
        assert_eq!(
            unavailable_reason(Needs::MacOs, &ctx).is_none(),
            cfg!(target_os = "macos")
        );
        assert_eq!(
            unavailable_reason(Needs::Linux, &ctx).is_none(),
            cfg!(any(target_os = "linux", target_os = "freebsd"))
        );
        let listed = filtered_commands(true, "")
            .iter()
            .map(|command| command.id)
            .collect::<Vec<_>>();
        for id in ["hide", "hide-others", "install-desktop-integration"] {
            assert!(
                listed.contains(&id),
                "{id} should be listed on every platform"
            );
        }
    }

    #[test]
    fn go_to_is_findable_by_its_label_and_by_its_old_reveal_wording() {
        assert_eq!(
            filtered_commands(true, "go to")
                .first()
                .map(|command| command.id),
            Some("reveal-commit")
        );
        for query in ["reveal", "sha", "revision"] {
            assert!(
                filtered_commands(true, query)
                    .iter()
                    .any(|command| command.id == "reveal-commit"),
                "{query:?} should still find Go to"
            );
        }
        assert!(
            filtered_commands(false, "go to").is_empty(),
            "there is nothing to go to without a repository"
        );
    }

    #[test]
    fn open_remote_in_browser_is_findable_by_forge_words() {
        assert_eq!(
            filtered_commands(true, "open remote")
                .first()
                .map(|command| command.id),
            Some("open-remote-in-browser")
        );
        for query in ["browser", "github", "gitlab", "web"] {
            assert!(
                filtered_commands(true, query)
                    .iter()
                    .any(|command| command.id == "open-remote-in-browser"),
                "{query:?} should find Open remote in web browser"
            );
        }
        assert!(
            !filtered_commands(false, "open remote")
                .iter()
                .any(|command| command.id == "open-remote-in-browser"),
            "there is no remote without a repository"
        );
    }

    #[test]
    fn open_remote_in_browser_shows_the_chord_it_is_bound_to() {
        let entry = COMMANDS
            .iter()
            .find(|command| command.id == "open-remote-in-browser")
            .expect("the palette offers Open remote in web browser");
        // `bind_app_keys` binds `secondary-k`; the label is kept in sync by hand.
        assert_eq!(entry.shortcut, Shortcut::Secondary("K"));
        let expected = if cfg!(target_os = "macos") {
            "Cmd+K"
        } else {
            "Ctrl+K"
        };
        assert_eq!(entry.shortcut.label().as_deref(), Some(expected));
        assert_eq!(entry.label, crate::menu_labels::OPEN_REMOTE_IN_BROWSER);
        assert_eq!(entry.category, "Remotes");
        assert!(entry.requires_repo);
        assert_eq!(entry.needs, Needs::RemoteWebPage);
    }

    #[test]
    fn remote_web_page_need_reports_its_context_reason() {
        let mut ctx = PaletteContext::default();
        assert_eq!(unavailable_reason(Needs::RemoteWebPage, &ctx), None);
        ctx.remote_web_page_unavailable = Some("Add a remote first");
        assert_eq!(
            unavailable_reason(Needs::RemoteWebPage, &ctx),
            Some("Add a remote first")
        );
    }

    #[test]
    fn rename_branch_is_available_for_repository_commands() {
        let matches = filtered_commands(true, "rename branch");
        assert_eq!(
            matches.first().map(|command| command.id),
            Some("rename-branch")
        );
        assert!(
            filtered_commands(false, "rename branch").is_empty(),
            "Rename Branch requires an active repository"
        );
    }

    #[test]
    fn rebase_onto_is_available_for_repository_commands() {
        let matches = filtered_commands(true, "rebase onto");
        assert_eq!(matches.first().map(|command| command.id), Some("rebase"));
        assert!(
            filtered_commands(false, "rebase onto").is_empty(),
            "Rebase Onto requires an active repository"
        );
    }
}
