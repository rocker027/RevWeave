# Reviewing changes across branches

[繁體中文](review-workflows.zh-TW.md)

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
