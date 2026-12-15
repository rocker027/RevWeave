# Worktree Finish

Worktree Finish lets you integrate one or more feature/issue worktrees into a single local target branch from RevWeave, with explicit preview, conflict handling (manual or via Orca CLI), Git state verification, and conservative batch-end folder cleanup.

## Entry points

- **Worktrees tab**: click **Finish…** (`收尾…`) on a feature worktree's row. RevWeave adds that source to the finish plan. The default target is the primary worktree's current local branch, unless a kept plan already names one. A banner above the list shows a running finish with its progress, and **View queue** (`查看佇列`) reopens it from another checkout of the same repository in the same window. When a plan is kept for the repository, the banner shows its size, and **Resume** (`繼續`) opens it.
- **Worktree row context menu**: **Finish into…** (`收尾到…`) pre-selects that worktree.
- **Worktrees section menu**: **Finish worktrees…** (`收尾工作樹…`) opens the workspace with all worktrees listed.
- **Command palette**: `Finish Worktrees…` (`finish-worktrees` / `收尾工作樹…`).
- **Sidebar branch drag-and-drop**: dropping a local branch checked out in another worktree onto another local branch offers cross-worktree **Finish … into …** and **Rebase … onto …** entries.

The toolbar resumes the repository's plan or opens an empty one. Opening Finish while a run is active takes you back to its queue. An entry with an explicit target or mode, such as a branch drop, adds its source to the existing plan and applies that choice to the **whole batch**. Review all sources before confirming. A new plan defaults to the primary checkout's branch. If the primary checkout is bare, detached or itself selected as a source, choose a local target in the header. Changing the target refreshes the preview and takes that branch out of the plan if it was a source.

While the plan or the queue is open, the **Worktrees** tab stays selected and shows the plan's size or the queue's progress, for example `Worktrees · Plan 3` or `Worktrees · 2/5`. The plan is kept when you choose another tab or switch to another checkout of the same repository. The next Finish in any checkout of that repository resumes it with its target, mode, order and options. With no menu or inspection open, `Esc` or Back returns to the worktree list and keeps the plan. **Cancel** discards it. Closing the queue returns to the list without stopping the run.

## Reviewing worktrees

Search by branch or folder and filter the list by changes, commits behind the primary checkout, or conflicts. The detail pane follows the active checkout and shows its three latest commits. Click a row to switch checkouts. The row buttons open local changes (•), a comparison of the two committed tips (↑), a sync preview (↓), or a conflict (⚠). Sync brings the base into the linked checkout. Finish in merge mode brings the source into the target.

Select a recent commit or an incoming commit in the sync preview to open it in the graph. The checkout stays active and the sync preview closes without running Git writes. Press `.` in the graph to return to this checkout’s HEAD. Wider message headers also offer **HEAD** and **Go to…** for navigating by branch, tag or commit.

With focus in the worktree list, type `/` to search. Use `↓` from the search field to focus the first available result. Use `↑`, `↓`, `Home` and `End` to navigate visible checkouts, then `Enter` to switch. In the finish plan and the queue, the same navigation keys change the item being inspected. In the plan, `Option+↑/↓` on macOS or `Alt+↑/↓` elsewhere changes the order of planned sources.

1. Choose **Finish…** on a worktree to open the finish plan with that source. The plan lists the target first. The sources follow in execution order, then the other worktrees, then those that cannot be finished, each with its reason.
2. Each row's action menu sets **Finish**, **Squash** or **Skip**. With the list focused, **Space** adds or skips the focused row and **S** toggles squash. New sources go to the end of the plan. Click a branch name to inspect it. **Open worktree** in its details returns to the worktree list and requests that checkout. Use **Resume** to review a fresh preview there. Opening a linked checkout does not uncheck **Remove folder**.
3. Review **Merge** or **Rebase** and the target branch. The preview shows up to three commit subjects. Expand the counts to inspect more commits and changed paths. Drag a row by ⠿, or use **Move up** and **Move down** on the row, to adjust execution order. **Remove folder** on a planned row removes that folder after the whole finish, once its checks pass. Each source row compares against the initial target. Use **Simulate merge order** to see how earlier merges affect the next steps.
4. Check the folder paths and confirm the operation. A single source opens directly in the result pane. In a batch, **Return to paused item** takes you back to the step that needs attention after inspecting another source.

When several sources in a **Merge** preview change the same path, expand
**Paths changed by multiple sources**. Choose a path, then pick a **Left**
and **Right** source. Selecting the opposite side swaps them. This leaves the
merge order unchanged.

**Compare file** reads that literal path at both pinned commits. It shows
UTF-8 text files up to 2 MiB per side and reports identical or missing
files separately. **Full comparison** opens the usual comparison of both
tips. **Back to Finish** returns to the original order and refreshes the
preview after a full comparison. If a checkout or target has moved, refresh
the preview first. Sharing a path alone does not predict a conflict.

## Previewing a sync

Check **From** and **Update** before syncing. **Tracking branch** uses the locally stored upstream of the primary branch without fetching. The preview lists up to eight of the newest incoming commits. A fast-forward is recommended when there are no local commits to replay and tracked files are clean. When histories diverge, a merge keeps both histories. With tracked edits, an eligible rebase uses `--autostash`. Restoring those edits can cause conflicts.

Use `←` and `→` in the strategy picker to choose among the available strategies. The recommendation stays visible. Only the confirmation button starts the chosen Git operation. Use `Esc` to cancel. If reading the incoming commits fails, refresh the preview before confirming.

## Semantics

| Mode | Squash unchecked (default) | Squash checked |
| --- | --- | --- |
| **Merge** | Runs `git merge --ff --no-edit -m <message> -- <locked-source-sha>` in the target host worktree (fast-forward, merge commit, or nothing new). | Runs `git merge --squash --no-commit -- <locked-source-sha>` in the target host worktree and commits one single-parent commit through RevWeave. Git does not consider the source branch merged. |
| **Rebase** | Runs `git rebase --no-rebase-merges --no-update-refs --no-autosquash --no-autostash -- <locked-target-sha>` in each source worktree. Rewrites source history; the target branch **does not move** and is not merged into yet. | Rebases onto `<locked-target-sha>` first to flatten history, then compresses `<locked-target-sha>..HEAD` into a single commit on top of target via `squash_commits_with_output`. Target branch still does not move. |

Both per-source options (**Squash** and **Remove folder after finish**) start unchecked.

Before confirming, the summary shows the source order, which branches will change, and the full path of each folder selected for removal. If the preview is blocked, fix the reported issue and click **Refresh preview**.

For a merge, the preview identifies ignored files in the target checkout that incoming changes would overwrite. RevWeave checks again before merging. Move the reported local file aside before retrying.

### Simulate merge order

Select **Merge** and two or more sources with **Squash** off. When the individual previews are ready, choose **Simulate merge order** in the details pane. The list starts at the displayed target commit and shows each source in order. A fast-forward advances the projected tip. A clean non-fast-forward merge creates a temporary commit with both parents. An already included source leaves the projected tip unchanged.

At the first predicted conflict, review the listed paths. A conflict or an unknown result stops the simulation, and later steps are marked **Not simulated**. Use **Move up** or **Move down** and run the simulation again to compare another order. You can cancel a running simulation. If a branch or worktree has changed, refresh the preview first.

This is an estimate using local commits and the projected target's committed attributes. Git runs in a private temporary repository and discards the synthesized objects. It does not include uncommitted edits or machine-specific attribute overrides. Configured custom merge drivers make the preview unavailable. The result never authorizes an operation. Confirmation, per-step checks and cleanup checks still run independently.

## Target host & temporary worktrees

- **Merge into** runs in the open tab if the target branch is checked out there, otherwise in the linked worktree where it is checked out.
- If the target branch is not checked out anywhere, a dedicated temporary worktree is created under RevWeave's per-user state directory (`worktree-finish-temp/`) **only after explicit confirmation**. If conflicts or uncommitted changes remain, the temporary worktree is kept and its exact path is shown.
- **Rebase onto** operates directly inside each source worktree and never checks out the target branch.

## Conflicts, Orca dispatch, and Git verification

- The queue pauses at the first conflict while preserving earlier completed items.
- Click a conflicted filename to open it in the checkout where Git paused. An unmerged file opens in the three-way resolver. A file with leftover conflict markers opens in the working-file viewer. After editing and staging, reopen the queue and click **Recheck** to inspect Git's current state.
- **Return to workspace** leaves the confirmed run active. Reopen it from the toolbar or the Worktrees page. **Stop finish, keep conflict state** ends the batch and preserves the current Git operation. Previously completed items still undergo any requested cleanup checks.
- **Restore this item and continue** attempts to undo the current integration before skipping it. For a squash merge conflict, Git has no `MERGE_HEAD`. RevWeave checks the conflict baseline, restores only squash-owned paths and cleans up `SQUASH_MSG`. If those paths have been edited or cannot be verified, it refuses the restore.
- For a regular merge or rebase, restoration runs `git merge --abort` or `git rebase --abort` only after checking for local paths at risk. If an untracked file, ignored file or empty directory blocks the restore, RevWeave preserves the conflict state and reports the blocking path as a failure. The result summary counts integrations, unchanged sources, skips, failures and folder cleanup separately.
- **Resolve with AI** (讓 AI 解決衝突) uses the same Orca agent preference as commit message generation. It selects the default agent installed for that local conflict worktree, falling back to the first installed agent. The agent receives the conflict paths and instructions to resolve and stage them. The queue checks the agent’s progress while open. Review the resulting Git changes and choose **Continue** when ready. If the Git operation or conflict files changed since the last inspection, recheck the worktree before dispatching.
- Users may resolve conflicts manually in a tab or dispatch a dynamically discovered Orca agent (`orca agent installed` / `orca agent launch` / `orca agent list`, resolved via `ORCA_CLI_COMMAND` or `PATH` with argument arrays and never shell concatenation) in the exact conflict site worktree (target host for Merge, source worktree for Rebase). Launches are non-reentrant while in flight, and uncertain/missing launch receipts block duplicate launches.
- **Agent completion is never treated as Git completion.** RevWeave always re-snapshots the conflict worktree and reconciles against the pre-step HEAD snapshot:
  - Conflicts cleared, operation still active → **Awaiting review** (never auto-committed on `rerere.autoUpdate`).
  - External or agent commit matching expected shape → **Adopt commit** or **Rollback**. Rollback checks that HEAD still matches the reviewed commit and that restoring the old tree would preserve local work. After a successful rollback you can retry or skip the item. Adopting an externally completed rebase still performs a requested squash when several commits remain.
  - External abort back to pre-step HEAD → **Aborted** (requeueable, never misclassified as "nothing new").
  - Source or target HEAD moved → **Refresh preview** re-runs preview and requires a fresh confirmation with the new fingerprint before any write executes.
  - Unexpected HEAD, branch switch (even at the same SHA), or dirty state → **Paused** with cleanup cancelled for that source.

### Inspect changes after agent assistance

After a delegated conflict, **Recheck Git** compares the current checkout with the first request at this stop. The same report is available for ordinary cherry-pick, revert and rebase requests. It separates the original conflict paths, remaining markers or unmerged entries, staged edits and other paths that changed. An edit may have come from any application or person with access to the checkout.

Choose a file's **Staged**, **Working tree** or **Conflict** action to inspect its current state. A path that returned to a clean state may have no diff left. Changes inside ignored or untracked files may only be identifiable as a group. An incomplete snapshot or a different Git stop requires manual inspection. Rechecking never resends a request or advances the operation.

## Batch-end cleanup

- Cleanup runs only at the end of the batch, only for verified completed items where **Remove folder** was checked, and **never** passes `--force` or deletes local branches.
- Before removing any folder, RevWeave re-verifies (including inside the repository mutation gate): `common_dir` identity, not primary/bare, HEAD matches completion snapshot, branch unchanged and not detached, completely clean (no staged/unstaged/untracked changes), no in-progress Git operation, not locked, no initialized submodules, Git-ignored paths and contents match the preview SHA-256 fingerprint (keeping the folder whenever ignored files changed or cannot be reliably fingerprinted), no connected RevWeave terminal launched in that worktree or a subdirectory, and no active or unverifiable known Orca agent session.
- Any failed check keeps the folder intact and records the exact reason. Runs live in memory only and never auto-resume or auto-clean after an application restart.
- Automatic removal also keeps a checkout with `assume-unchanged` or `skip-worktree` index entries, whose working contents Git status can hide. A temporary target containing ignored files is kept so you can inspect them at the reported path.

## Known limitations

- RevWeave records each terminal tab’s launch directory. A later shell `cd` into a different worktree is invisible to cleanup. Close that terminal before removing the worktree.

- **Finish protection spans windows of one RevWeave process.** A confirmed queue reserves its repository, source and target branches, and integration sites. Other windows can navigate to its owner and can still edit and stage conflict resolutions. They cannot take over the queue, advance or abort the protected operation, or fetch into a protected branch. Closing the owner stops queued writes from starting. Already running writes keep their reservation until they return. Another process, terminal or Git client can still change the checkout. Inspect the Git state after closing a window during a run.

## All open repositories

In the main **Worktrees** page, select **All repositories** to inspect this
window's open repositories. A shared Git directory appears once, even when
several of its checkouts are open. Search by branch or path and filter by
local changes, commits behind the primary checkout, conflicts or agent activity.

On opening this overview, RevWeave asks the local Orca CLI for sessions at
each registered checkout, one checkout at a time. **Active Orca** includes
working, waiting and blocked sessions. **Finish reports** shows the last report
from active Finish queues in this window, separately from that lookup.
**Unverified** includes pending, failed, unavailable, incomplete and expired
lookups. A complete list with no active sessions means only that none were
observed by Orca at that moment. **Recheck Orca** refreshes the observations
without rescanning Git. Results expire after 60 seconds or on leaving the
overview. Cleanup always runs its own checks.

The overview checks up to two repositories at once. Each result appears as
soon as it arrives. The progress list shows the most recent successful update
in local time. Choose **Retry** on a failed repository or **Refresh** on a
single repository to keep the other results. The toolbar **Refresh** starts a
new scan of the window. Both preserve the search and filter. A checkout with
unknown status may still have changes. Selecting a row verifies its Git
registration again and opens the checkout, reusing an existing tab when possible.

### Retained targets

When a merge target is not checked out, Finish proposes a unique temporary
path. Only confirmation reserves that path. An existing directory, even an
empty one, requires a new preview.

After a run, open **All repositories → Retained targets**. RevWeave recognizes
a target only if its private record matches the checkout and its Git
registration. Older folders without a record need manual inspection. A changed
branch or tip disables the cleanup action. Close tabs and terminals using the
target, stop agents there, and review any local files first.

Select **Clean up temporary tree…** and check the path, branch and commit.
Cancel is the default. Removal rechecks ownership, occupancy and local state.
It keeps dirty, ignored, locked or unverifiable checkouts. It never forces
removal or deletes the branch. Refresh the list after fixing a blocker.

## AI help outside Finish

During a rebase, cherry-pick or revert with unresolved files, select
**Resolve with AI…**. Check the current step and paths before sending. The
local Orca agent has access to this checkout without isolation. RevWeave asks
it to resolve and stage those files only. If the step or local files change
before dispatch, or their contents cannot be verified, inspect the checkout
again. Large ignored directories may exceed the verification budget.

After the agent responds, review the actual staged diff and Git status before
continuing. RevWeave does not automatically continue, skip or abort the step.
