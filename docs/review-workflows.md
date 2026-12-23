# Reviewing changes across branches

[繁體中文](review-workflows.zh-TW.md)

## Return to a worktree or stage a file

In a narrow window or at large text sizes, open **Filter** to see the
options. Choose **All** to clear the filter.

Reopen **Worktrees → All repositories** in the same window to resume your
search, filter and scroll position while at least one original repository
remains. Rows marked **Updating… Previous results** are read-only until
that repository finishes refreshing.

Press `F4` to move to the next file or `F1` to go back. You can keep
stepping while the preview loads. Check the filename before acting.

In the changes list or a working-tree text diff, press and release `Space`
to stage or unstage one file and inspect the next. If RevWeave is switching
files, loading or busy, check the selection and try again once it is ready.
Skipped actions are never queued. To change several files at once,
select them together in the list and press `Space` once.

To keep a single file open, click **Stage** or **Unstage** in the diff
bar. The same file opens in the other list. To stage only part of a
file, select lines or focus a change block in the diff and press `S`.
Wait for the diff to refresh and review what remains before acting again.

## Check which files will be discarded

From the unstaged list or an unstaged working-tree diff, press `Cmd-U` on
macOS or `Ctrl-U` elsewhere. Review the filenames and the action beside each
one. Deletions appear first. Press `End` to see the last row or `Esc` to
cancel. RevWeave cannot undo a discard.

- **Restore** replaces unstaged edits with the staged version.
- **Delete** removes an untracked file directly. **Delete added** removes a
  newly staged file from the index and disk. Check the list before confirming
  a selection that contains both staged and unstaged edits.
- Conflicts take Git’s **ours** side and are staged as resolved. If that side
  has no file, the path is deleted.
- Discarding all unstaged changes skips submodules. Resetting a submodule
  from its own row can discard local changes inside it.

A folder discard cannot remove a newly staged submodule, because that
would also edit `.gitmodules` outside the folder. If you intend to remove
the submodule, first back up local files and any unpushed commits.
**Remove submodule** removes its local checkout and Git data.

If the selection or status changes, review the updated list and confirm
again. A refused discard keeps the remaining files selected.
RevWeave checks the requested paths against Git before writing. This check does not
lock files against other editors or detect every edit within the same
status. Save a copy first if you might need the original contents.

## Pick up a review

Compare two commits. Click the circle beside a file to mark that version as
reviewed. Compare the updated branch against the same base to reuse those
marks. **To do** includes new files and files needing another look. **Recheck**
shows previously marked paths whose comparison changed. Use **Seen** to
revisit reviewed files, and click a check mark to clear it.

The key includes the resolved base commit and file path. RevWeave checks the
old and new object IDs, file modes and rename source where applicable. A new
path or a different merge base can appear as a new item. Local preferences
keep up to 4,096 marks per repository. A working directory comparison or a
file without a reliable version cannot reuse a mark.

Select a **Recheck** file, then choose **Since last review**. The read-only
pane compares the last marked blob for this base and path with the current
blob. The two short object IDs identify the versions, even across branches.
**Full diff** returns to the original comparison. Neither action marks a file.
The preview needs two local UTF-8 text blobs of at most 2 MiB each with
matching regular or executable modes. Incompatible revisions, renames,
deletions and unavailable blobs keep the full comparison visible.

## Collect review comments

1. In a two-commit comparison, select a file and open **Review comments…**.
   Save each comment before changing files. Reopen the panel to edit or remove
   earlier comments. Drafts belong to this comparison and window and are
   cleared when the repository closes.
2. **Preview request** shows the exact base, tip, filenames and feedback.
   **Copy request** works without Orca. Paths and comments are JSON data.
   Each comment can contain up to 8 KiB. A request accepts up to 100 comments
   and 24 KiB of filenames and feedback, subject to the encoded size limit.
3. **Send to Orca…** shows a separate confirmation. Check the branch and path.
   This uses the default local Orca agent in the actual checkout. It can edit
   files and send information to its model. A local receipt retains the request.
   A clean worktree on a branch at the reviewed tip is required. The app
   rechecks the target just before dispatch and never stages, commits or pushes
   for you. Review the changes yourself. If a report is missing, check the
   existing Orca conversation before retrying.

## Find the commit that changed a line

In History, press **Cmd-F** (macOS) or **Ctrl-F**, then choose **Code…**.
**Changed lines** finds additions or deletions containing the literal text.
**Count changed** finds commits where a file gained or lost occurrences.
For example, editing `limit = 4` to `limit = 8` matches `limit` in the first mode
only. Choose **HEAD** or **All local branches**. Optionally enter an exact
repository-relative file or directory. Wildcards are literal.

Press **Enter** or **Search** and click a result to open that commit.
Search is case-sensitive and local, with up to 200 results. It uses Git's
`-G` and `-S` searches without rename detection, external diff or text conversion.
Use **Cancel** to stop a run or **Commits** to return to regular history find.

## Split a mixed change

Select **Suggest a commit split…** in the changes pane to review groups of
unstaged files. The local rules pair source and test names, group package
manifests with lockfiles, and use repeated edits or shared folders as clues.
Select a group, review its diff, then use the usual staging and commit controls.
Selecting a group leaves the index and HEAD unchanged.

Review partly staged files by hunk. For a single changed file, load a diff
with multiple hunks to see the suggestion. While Git is busy, conflicts are
unresolved or either list has more than 512 entries, use the regular controls.

## Check branches before cleanup

Open **Branches** and choose a base. The three filters for unused local
branches exclude protected and checked-out branches.

| Filter | What it tells you |
| --- | --- |
| In base | The base contains every commit. A possible squash merge does not qualify. |
| Tip ≥30 days | The latest commit is at least 30 days old. The branch may still be in use. |
| Missing tracking ref | An upstream is configured but the local tracking ref is missing. Fetch and check the remote before drawing conclusions. |

See [Worktree Finish](worktree-finish.md) for reviewing shared paths, resolving
conflicts and removing retained targets. See [Reflog](reflog.md) for comparing
checkpoints, undoing eligible operations or creating a rescue branch.
