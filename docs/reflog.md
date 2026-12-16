# Reflog

The reflog panel lists where `HEAD` has pointed, newest first. Clicking an entry
selects its commit in the details pane.

## Rescuing a commit

A hard reset, a rebase, or an amend can leave a commit that no branch reaches.
Its reflog entry still points at it. To get it back without touching the working
tree, right-click the entry and choose **Create branch here…**.

The branch prompt opens with **Checkout** off, so only the branch is created; it
appears under **Local Branches** in the sidebar, and in the graph whenever the
history scope includes it (a scope reachable from HEAD alone does not). That
creation can be undone with `Cmd-Z` / `Ctrl-Z`, like any branch creation. Turn
Checkout on in the prompt to switch to the new branch as well; checking out ends
what Git Undo can undo.

A branch keeps only the commit and its history. Changes that were never committed
are not in the reflog and cannot be rescued this way.

## Resetting to an entry

The same menu offers **Reset (--soft)**, **Reset (--mixed)** and **Reset (--hard)**
to the entry's commit, with the same confirmation as the history log's commit menu.
A hard reset discards uncommitted changes.

## AI checkpoints

Open **Reflog → AI checkpoints** to read up to 500 recent refs in
`refs/claude/`, `refs/codex-backups/`, `refs/orca/checkpoints/` and
`refs/t3/checkpoints/`. The list shows commits only and sorts them by commit
date. This view leaves the [history filters](hidden-refs.md) unchanged. Choose
**Refresh** to read new refs. The filter searches the ref, subject and commit ID.

**Group identical trees** folds matching refs that have the same file snapshot.
Click the arrow and count to see the individual refs. Filtering runs before
grouping, so you can find a ref even when its group was collapsed. **Hide
unchanged** hides a commit only when its sole parent has the same tree.
Root commits, merges and entries with unknown parent data stay eligible.
Both options start off and leave every ref intact. A pinned base stays fixed
while you filter. Refresh reads a new list and clears the selection and base.

Select a row to compare its recorded commit with HEAD. Choose **Set base** and
then another row to compare two checkpoints. **Rescue branch…** opens a branch
prompt at the selected commit with checkout off. The prompt uses the captured
commit ID even if the tool has since moved its ref. An unreachable commit may
eventually be pruned by Git.

## Recovery

**Reflog → Recovery** shows the current session's undoable and redoable Git
operations. Each changed ref links to its recorded before and after commits
when available. Compare those commits or open a rescue branch prompt at either
one. Only the next entry on each stack offers Undo or Redo. If the visible
entry has been replaced, review the new entry before retrying. The original
branch checks and expected commit checks still apply.

The journal retains up to 50 operations per repository. Operations outside
the journal, including a checkout or rebase, may clear it. The recent HEAD
snapshots below it come from Git's reflog and remain available independently.
