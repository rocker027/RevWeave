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
