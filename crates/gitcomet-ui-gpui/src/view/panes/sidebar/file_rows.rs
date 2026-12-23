use super::*;
use std::path::Path;

#[derive(PartialEq, Eq)]
pub(super) struct FileRowsKey {
    pub(super) repo: RepoId,
    pub(super) lifetime: u64,
    pub(super) revision: u64,
    pub(super) options: TextSearchOptions,
    pub(super) documents: u64,
    pub(super) collapsed: bool,
}

impl SidebarPaneView {
    pub(super) fn file_entries(&self) -> &[FileEntry] {
        self.active_repo()
            .and_then(|repo| repo.file_browser.entries.ready())
            .map_or(&[], |entries| entries.as_slice())
    }
}

impl FileBrowserVisibleRow {
    pub(super) fn path<'a>(&'a self, entries: &'a [FileEntry]) -> Option<&'a Path> {
        match self {
            Self::FileSetFile { path, .. } => Some(path.as_path()),
            Self::Entry { entry_index, .. } => entries.get(*entry_index).map(|e| e.path.as_path()),
            Self::FileSetHeader { .. } | Self::NameEntry { .. } => None,
        }
    }
}

#[derive(Default)]
pub(super) struct FileNavigation {
    pub(super) rows: Rc<[FileBrowserVisibleRow]>,
    pub(super) matches: Rc<[usize]>,
    pub(super) cursor: Cell<Option<usize>>,
}

impl FileNavigation {
    pub(super) fn new(rows: Rc<[FileBrowserVisibleRow]>, searching: bool) -> Self {
        let matches = if searching {
            rows.iter()
                .enumerate()
                .filter_map(|(ix, row)| match row {
                    FileBrowserVisibleRow::FileSetFile { .. }
                    | FileBrowserVisibleRow::Entry {
                        search_match: true, ..
                    } => Some(ix),
                    _ => None,
                })
                .collect()
        } else {
            Rc::default()
        };
        Self {
            rows,
            matches,
            cursor: Cell::new(None),
        }
    }

    pub(super) fn focused_row(
        &self,
        entries: &[FileEntry],
        path: &Path,
        tree_only: bool,
    ) -> Option<usize> {
        let matches = |row: &FileBrowserVisibleRow| {
            (!tree_only || row.entry_index().is_some()) && row.path(entries) == Some(path)
        };
        if let Some(ix) = self.cursor.get()
            && self.rows.get(ix).is_some_and(matches)
        {
            return Some(ix);
        }
        let found = self.rows.iter().position(matches);
        self.cursor.set(found);
        found
    }

    pub(super) fn tree_destination(&self, key: &str, current: Option<usize>) -> Option<usize> {
        let entry = |ix: &usize| self.rows[*ix].entry_index().is_some();
        let mut indices = 0..self.rows.len();
        match (key, current) {
            ("end", _) => indices.rev().find(entry),
            ("up", Some(ix)) => (0..ix).rev().find(entry).or(Some(ix)),
            ("down", Some(ix)) => (ix + 1..self.rows.len()).find(entry).or(Some(ix)),
            _ => indices.find(entry),
        }
    }
}
