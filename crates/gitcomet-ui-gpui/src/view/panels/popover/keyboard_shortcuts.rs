//! The keyboard shortcut reference: a default dialog listing the shortcut
//! documentation and the live commands, searchable and grouped by where they work.

use super::*;
use crate::kit::components::Shortcut;
use crate::kit::{Scrollbar, ScrollbarAxis};
use crate::localization::Language;
use crate::view::command_palette::{self, CommandEntry};
use gitcomet_markdown::{MarkdownPreviewRowKind, parse_markdown};
use gpui::{ListAlignment, ListOffset, ListState};
use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::OnceLock;

mod translations;

const SHORTCUTS: &str = include_str!("../../../../../../docs/shortcuts.md");
const EXPLORER: &str = include_str!("../../../../../../docs/file-management.md");
const ESTIMATED_ROW_HEIGHT: f32 = 44.0;
const DIALOG_WIDTH_PX: f32 = 960.0;
const DIALOG_HEIGHT_PX: f32 = 760.0;
const RAIL_WIDTH_PX: f32 = 200.0;
// Below this width, a side rail leaves less than two readable columns.
const NARROW_DIALOG_PX: f32 = 700.0;
/// Room the centered placement leaves around the dialog: its 80px top
/// offset plus a bottom margin.
const WINDOW_INSET_PX: f32 = 104.0;
/// Preferred is the floor: the panel takes the window-fitted width itself.
pub(super) const WIDTH: PopoverWidthSpec = PopoverWidthSpec::range(360.0, 360.0, DIALOG_WIDTH_PX);

#[derive(Clone, Debug)]
struct Entry {
    category: String,
    action: String,
    keys: Vec<String>,
    note: String,
    category_zh_tw: Option<&'static str>,
    action_zh_tw: Option<Cow<'static, str>>,
    note_zh_tw: Option<&'static str>,
}

impl Entry {
    fn category(&self, language: Language) -> &str {
        language.text(
            &self.category,
            self.category_zh_tw.unwrap_or(&self.category),
        )
    }

    fn action(&self, language: Language) -> &str {
        language.text(
            &self.action,
            self.action_zh_tw.as_deref().unwrap_or(&self.action),
        )
    }

    fn note(&self, language: Language) -> &str {
        language.text(&self.note, self.note_zh_tw.unwrap_or(&self.note))
    }

    fn search_index(&self, language: Language) -> SearchIndex {
        let mut text = format!(
            "{} {} {} {}",
            self.category,
            self.action,
            self.keys.join(" "),
            self.note
        );
        if language == Language::TraditionalChinese {
            let _ = write!(
                text,
                " {} {} {}",
                self.category(language),
                self.action(language),
                self.note(language),
            );
        }
        SearchIndex {
            text: text.to_lowercase(),
            chords: searchable_chords(&self.keys),
        }
    }

    #[cfg(test)]
    fn matches(&self, query: &str, language: Language) -> bool {
        self.search_index(language).matches(&search_terms(query))
    }
}

struct SearchIndex {
    text: String,
    chords: Vec<String>,
}

enum SearchTerm {
    Text(String),
    Chord(String),
}

impl SearchIndex {
    fn matches(&self, terms: &[SearchTerm]) -> bool {
        terms.iter().all(|term| match term {
            SearchTerm::Text(word) => self.text.contains(word),
            // A modifier-only query can end at a key boundary while the
            // user is still typing. Cmd+D must never match Cmd+Down.
            SearchTerm::Chord(chord) => self.chords.iter().any(|label| {
                label
                    .strip_prefix(chord.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('+'))
            }),
        })
    }
}

fn search_terms(query: &str) -> Vec<SearchTerm> {
    query
        .split_whitespace()
        .map(|word| {
            normalized_chord(word)
                .map(SearchTerm::Chord)
                .unwrap_or_else(|| SearchTerm::Text(word.to_lowercase()))
        })
        .collect()
}

fn searchable_chords(labels: &[String]) -> Vec<String> {
    let mut chords = Vec::new();
    for label in labels {
        // The switch-tab entry displays just the endpoints, e.g. Cmd+1 … Cmd+9.
        if let Some((first, last)) = label.split_once(" … ")
            && let Some(prefix) = first.strip_suffix("+1")
            && last.strip_suffix("+9") == Some(prefix)
        {
            chords.extend((1..=9).filter_map(|n| normalized_chord(&format!("{prefix}+{n}"))));
        } else {
            chords.extend(label.split_whitespace().filter_map(normalized_chord));
        }
    }
    chords
}

/// Search complete chords in the keycaps, even if other actions' notes
/// mention the same combination.
fn normalized_chord(token: &str) -> Option<String> {
    let token = token
        .to_ascii_lowercase()
        .replace('⌘', "cmd+")
        .replace('⌃', "ctrl+")
        .replace('⌥', "alt+")
        .replace('⇧', "shift+");
    let mut key = token.as_str();
    let mut label = String::new();
    while let Some((modifier, rest)) = key.split_once(['+', '-']) {
        let prefix = match modifier {
            "cmd" | "command" => "cmd+",
            "ctrl" | "control" => "ctrl+",
            "alt" | "option" | "opt" => "alt+",
            "shift" => "shift+",
            "fn" => "fn+",
            _ => break,
        };
        label.push_str(prefix);
        key = rest;
    }
    if label.is_empty() {
        return None;
    }
    if key.is_empty() {
        label.pop();
    } else {
        label.push_str(key);
    }
    Some(components::ordered_shortcut_label(&label))
}

pub(super) struct State {
    language: Language,
    entries: Vec<Entry>,
    search_index: Vec<SearchIndex>,
    categories: Vec<String>,
    selected: Option<String>,
    query: String,
    rows: Vec<HelpRow>,
    scroll: ListState,
    estimated_row_height: Pixels,
    navigation_scroll: ScrollHandle,
    search_input: Option<Entity<components::TextInput>>,
    _search_subscription: Option<gpui::Subscription>,
}

enum HelpRow {
    Header(usize),
    Entry(usize),
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            language: Language::English,
            entries: Vec::new(),
            search_index: Vec::new(),
            categories: Vec::new(),
            selected: None,
            query: String::new(),
            rows: Vec::new(),
            scroll: ListState::new(0, ListAlignment::Top, px(0.0)),
            estimated_row_height: px(ESTIMATED_ROW_HEIGHT),
            navigation_scroll: ScrollHandle::new(),
            search_input: None,
            _search_subscription: None,
        }
    }

    fn reset(&mut self, extensions: &[CommandEntry], language: Language) {
        self.language = language;
        self.entries = catalog(cfg!(target_os = "macos"), extensions);
        self.search_index.clear();
        self.categories.clear();
        for entry in &self.entries {
            if !self.categories.contains(&entry.category) {
                self.categories.push(entry.category.clone());
            }
        }
        self.selected = None;
        self.query.clear();
        self.navigation_scroll.set_offset(point(px(0.0), px(0.0)));
        self.rebuild_rows();
    }

    fn category_label<'a>(&'a self, category: &'a str) -> &'a str {
        self.entries
            .iter()
            .find(|entry| entry.category == category)
            .map(|entry| entry.category(self.language))
            .unwrap_or(category)
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let terms = search_terms(&self.query);
        if !terms.is_empty() && self.search_index.is_empty() {
            self.search_index.extend(
                self.entries
                    .iter()
                    .map(|entry| entry.search_index(self.language)),
            );
        }
        for (category_ix, category) in self.categories.iter().enumerate() {
            if self
                .selected
                .as_ref()
                .is_some_and(|selected| selected != category)
            {
                continue;
            }
            let mut header_added = false;
            for (index, entry) in self.entries.iter().enumerate() {
                if entry.category != *category
                    || (!terms.is_empty() && !self.search_index[index].matches(&terms))
                {
                    continue;
                }
                if !header_added {
                    self.rows.push(HelpRow::Header(category_ix));
                    header_added = true;
                }
                self.rows.push(HelpRow::Entry(index));
            }
        }
        self.scroll
            .reset_with_uniform_height(self.rows.len(), self.estimated_row_height);
        self.scroll.scroll_to(ListOffset::default());
    }
}

/// Fills the reference and focuses its search field; part of `open_popover`.
pub(super) fn open(
    this: &mut PopoverHost,
    window: &mut Window,
    cx: &mut gpui::Context<PopoverHost>,
) {
    let language = Language::current(cx);
    this.keyboard_shortcuts
        .reset(crate::view::extension_host::palette_entries(cx), language);
    let input = search_input(this, window, cx);
    input.update(cx, |input, cx| {
        input.clear_transient_key_presses();
        input.set_placeholder(search_placeholder(language), cx);
        input.set_text("", cx);
    });
    let focus = input.read_with(cx, |input, _| input.focus_handle());
    window.focus(&focus, cx);
}

fn search_placeholder(language: Language) -> &'static str {
    language.text("Search actions or keys…", "搜尋操作或按鍵…")
}

fn search_input(
    this: &mut PopoverHost,
    window: &mut Window,
    cx: &mut gpui::Context<PopoverHost>,
) -> Entity<components::TextInput> {
    if let Some(input) = &this.keyboard_shortcuts.search_input {
        return input.clone();
    }
    let language = Language::current(cx);
    let input = cx.new(|cx| {
        components::TextInput::new(
            components::TextInputOptions {
                placeholder: search_placeholder(language).into(),
                ..Default::default()
            },
            window,
            cx,
        )
    });
    let subscription = cx.observe_in(&input, window, |this, input, window, cx| {
        if this.popover != Some(PopoverKind::KeyboardShortcuts) {
            return;
        }
        let keys = input.update(cx, |input, _| picker_nav::PickerNavKeys::take(input));
        // Escape normally arrives as `PopoverPromptDismiss`; this covers a
        // keymap without that binding.
        if keys.escape {
            this.close_popover_and_restore_focus(window, cx);
            return;
        }
        let help = &mut this.keyboard_shortcuts;
        let query = input.read(cx).text().trim();
        if query != help.query {
            help.query = query.to_owned();
            help.rebuild_rows();
            cx.notify();
        }
        if keys.arrow_up || keys.arrow_down {
            help.scroll
                .scroll_by(px(if keys.arrow_up { -72.0 } else { 72.0 }));
            cx.notify();
        }
    });
    this.keyboard_shortcuts.search_input = Some(input.clone());
    this.keyboard_shortcuts._search_subscription = Some(subscription);
    input
}

fn category(heading: &str) -> String {
    match heading {
        "App window shortcuts" => "Window",
        "Repository and layout shortcuts" => "Repository & layout",
        "Image preview shortcuts" => "Images & diagrams",
        "Editing" => "Text editing",
        "Cursor movement and selection" => "Cursor & selection",
        "Word movement and word deletion" => "Word editing",
        "Commit composer" => "Commit composer",
        "Commit message editor" => "Commit message editor",
        "History view shortcuts" => "Commit history",
        "Picker shortcuts" => "Pickers",
        "File history tab" => "File history",
        "Embedded terminal shortcuts" => "Terminal",
        "Diff view shortcuts" => "Diff & conflicts",
        "Context menu shortcuts" => "Context menus",
        "Focused diff window" => "Focused diff window",
        "Explorer" => "File explorer",
        other => other,
    }
    .to_owned()
}

fn doc_keys(value: &str, is_macos: bool) -> Vec<String> {
    if value == "Letter or digit shown beside the item" {
        return vec!["Letter".to_owned(), "Digit".to_owned()];
    }
    if value == "Cut, then Paste" {
        return vec!["Ctrl+X Ctrl+V".to_owned()];
    }
    let value = value
        .replace("Ctrl/Cmd", if is_macos { "Cmd" } else { "Ctrl" })
        .replace("Option/Alt", if is_macos { "Option" } else { "Alt" })
        .replace(" or ", ", ")
        .replace(" / ", ", ")
        .replace(" or double-click", "");
    value
        .split(", ")
        .map(str::trim)
        .filter(|key| !key.is_empty() && !matches!(*key, "None" | "—" | "double-click"))
        .map(|key| {
            let mut key = key
                .replace(" + ", "+")
                .replace("Arrow keys", "Arrows")
                .replace("arrow keys", "Arrows");
            for name in ["Option", "Cmd", "Ctrl", "Alt", "Shift", "Fn"] {
                key = key.replace(&format!("{name}-"), &format!("{name}+"));
            }
            components::ordered_shortcut_label(&key)
        })
        .collect()
}

fn documented(source: &str, is_macos: bool, explorer_only: bool) -> Vec<Entry> {
    let Some(document) = parse_markdown(source) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    let mut group = String::new();
    let mut platform_table = false;
    let mut shortcut_table = false;
    for row in document.rows {
        if let MarkdownPreviewRowKind::Heading { level: 2 | 3 } = row.kind {
            group = category(row.text.as_ref());
        }
        if explorer_only && group != "File explorer" {
            continue;
        }
        let Some(table) = row.table else {
            continue;
        };
        let cells: Vec<&str> = table
            .cells
            .iter()
            .map(|cell| &row.text[cell.range.clone()])
            .collect();
        if matches!(
            row.kind,
            MarkdownPreviewRowKind::TableRow { is_header: true }
        ) {
            platform_table = cells.get(1).is_some_and(|cell| *cell == "macOS");
            shortcut_table = platform_table || cells.get(1).is_some_and(|cell| *cell == "Shortcut");
            continue;
        }
        if !shortcut_table || cells.len() < 2 {
            continue;
        }
        let column = if platform_table && !is_macos { 2 } else { 1 };
        let Some(keys) = cells.get(column) else {
            continue;
        };
        // The history find-options row describes mouse controls, not hotkeys.
        if keys.contains("buttons") || *keys == "Drag or scroll" {
            continue;
        }
        let keys = doc_keys(keys, is_macos);
        if keys.is_empty() {
            continue;
        }
        let note_column = if platform_table { 3 } else { 2 };
        let action = cells[0];
        let note = cells.get(note_column).copied().unwrap_or("");
        result.push(Entry {
            category: group.clone(),
            action: action.to_owned(),
            keys,
            note: note.to_owned(),
            category_zh_tw: translations::category(&group),
            action_zh_tw: translations::action(action).map(Cow::Borrowed),
            note_zh_tw: translations::note(note),
        });
    }
    result
}

fn catalog(is_macos: bool, extensions: &[CommandEntry]) -> Vec<Entry> {
    static DOCUMENTED: [OnceLock<Vec<Entry>>; 2] = [OnceLock::new(), OnceLock::new()];
    let mut entries = DOCUMENTED[usize::from(is_macos)]
        .get_or_init(|| {
            let mut entries = documented(SHORTCUTS, is_macos, false);
            entries.extend(documented(EXPLORER, is_macos, true));
            entries
        })
        .clone();
    for command in command_palette::COMMANDS.iter().chain(extensions) {
        let key = match command.shortcut {
            Shortcut::None => continue,
            Shortcut::Secondary(suffix) => {
                format!("{}+{suffix}", if is_macos { "Cmd" } else { "Ctrl" })
            }
            Shortcut::Alt(suffix) => {
                format!("{}+{suffix}", if is_macos { "Option" } else { "Alt" })
            }
            Shortcut::Platform { macos, other } => if is_macos { macos } else { other }.to_owned(),
            Shortcut::MacOs(key) => {
                if is_macos {
                    key.to_owned()
                } else {
                    continue;
                }
            }
            Shortcut::Keystrokes(key) => components::keystrokes_label_for(key, is_macos),
        };
        let key = components::ordered_shortcut_label(&key);
        if entries.iter().any(|entry| entry.keys.contains(&key)) {
            continue;
        }
        let is_extension = command.id.starts_with("extension:");
        entries.push(Entry {
            category: if is_extension {
                "Extensions"
            } else {
                command.category
            }
            .to_owned(),
            action: command.label().into_owned(),
            keys: vec![key],
            note: String::new(),
            category_zh_tw: Some(if is_extension {
                "擴充功能"
            } else {
                command.localized_category(Language::TraditionalChinese)
            }),
            action_zh_tw: (!is_extension)
                .then(|| command.localized_title(Language::TraditionalChinese)),
            note_zh_tw: None,
        });
    }
    entries
}

fn row(
    this: &PopoverHost,
    entry: &Entry,
    index: usize,
    scale: ui_scale::UiScale,
    narrow: bool,
    cx: &mut gpui::Context<PopoverHost>,
) -> AnyElement {
    let theme = this.theme;
    let p = crate::ui_scale::scaler(scale);
    let language = this.keyboard_shortcuts.language;
    let row_index = index;
    let keys = entry.keys.iter().enumerate().flat_map(|(index, key)| {
        let separator = (index > 0).then(|| {
            div()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.foreground.disabled)
                .child(language.text("or", "或"))
                .into_any_element()
        });
        separator.into_iter().chain(std::iter::once(
            components::shortcut_keys(key, theme, scale)
                .debug_selector(move || format!("shortcut_help_key_{row_index}_{index}"))
                .into_any_element(),
        ))
    });
    let row = div()
        .id(("shortcut_help_row", index))
        .debug_selector(move || format!("shortcut_help_row_{index}"))
        .flex_shrink_0()
        .w_full()
        .flex()
        .map(|row| {
            if narrow {
                row.flex_col().items_start().gap(p(6.0))
            } else {
                row.items_center().gap(p(18.0))
            }
        })
        .px_2()
        .py(p(10.0))
        .border_b_1()
        .border_color(theme.colors.stroke.subtle)
        .child(
            div()
                .debug_selector(move || format!("shortcut_help_action_{index}"))
                .map(|action| {
                    if narrow {
                        action.w_full()
                    } else {
                        action.flex_1()
                    }
                })
                .min_w(px(0.0))
                .text_size(theme.ui_text(13.0))
                .child(entry.action(language).to_owned()),
        )
        .child(
            div()
                .map(|keys| {
                    if narrow {
                        keys.w_full()
                    } else {
                        keys.w(gpui::relative(0.48)).justify_end()
                    }
                })
                .flex()
                .flex_wrap()
                .gap(p(6.0))
                .children(keys),
        );
    let note = entry.note(language);
    if note.is_empty() {
        return row.into_any_element();
    }
    // Popovers hide gpui tooltips; their own tooltip host shows the note.
    let note = SharedString::from(note.to_owned());
    let (note_for_move, host_for_move, host_for_hover) = (
        note.clone(),
        this.tooltip_host.clone(),
        this.tooltip_host.clone(),
    );
    row.on_mouse_move(cx.listener(move |_, event: &MouseMoveEvent, _, cx| {
        let _ = host_for_move.update(cx, |host, cx| {
            host.on_mouse_moved(event.position, cx);
            host.set_tooltip_text_if_changed(Some(note_for_move.clone()), cx);
        });
    }))
    .on_hover(cx.listener(move |_, hovering: &bool, _, cx| {
        if !*hovering {
            let _ = host_for_hover.update(cx, |host, cx| host.clear_tooltip_if_matches(&note, cx));
        }
    }))
    .into_any_element()
}

fn rows(
    this: &PopoverHost,
    theme: AppTheme,
    scale: ui_scale::UiScale,
    narrow: bool,
    cx: &mut gpui::Context<PopoverHost>,
) -> AnyElement {
    let p = crate::ui_scale::scaler(scale);
    let language = this.keyboard_shortcuts.language;
    if this.keyboard_shortcuts.rows.is_empty() {
        return div()
            .debug_selector(|| "shortcut_help_empty".to_string())
            .p(p(32.0))
            .flex()
            .flex_col()
            .gap(p(8.0))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(language.text("No shortcuts found", "找不到相符的快捷鍵")),
            )
            .child(
                div()
                    .text_color(theme.colors.foreground.secondary)
                    .child(language.text(
                        "Try an action, a view, or a key name.",
                        "試試輸入操作、畫面或按鍵名稱。",
                    )),
            )
            .into_any_element();
    }
    gpui::list(
        this.keyboard_shortcuts.scroll.clone(),
        cx.processor(move |this, index, _, cx| {
            let help = &this.keyboard_shortcuts;
            match help.rows[index] {
                HelpRow::Header(category) => div()
                    .px_2()
                    .pt(p(22.0))
                    .pb(p(10.0))
                    .text_size(theme.ui_text(12.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.colors.foreground.secondary)
                    .child(help.category_label(&help.categories[category]).to_owned())
                    .into_any_element(),
                HelpRow::Entry(entry) => row(this, &help.entries[entry], index, scale, narrow, cx),
            }
        }),
    )
    .size_full()
    .into_any_element()
}

/// Any chord bound to Keyboard Shortcuts. Prompts unbind them, so the dialog
/// closes itself on one.
fn is_toggle(keystroke: &gpui::Keystroke) -> bool {
    let mods = keystroke.modifiers;
    mods.secondary()
        && !mods.alt
        && !mods.function
        && mods.number_of_modifiers() == if mods.shift { 2 } else { 1 }
        && matches!(keystroke.key.as_str(), "/" | "?")
}

pub(super) fn panel(
    this: &mut PopoverHost,
    window: &Window,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let scale = popover_ui_scale(cx);
    let p = crate::ui_scale::scaler(scale);
    let window_size = crate::kit::window_chrome::window_surface_bounds(window).size;
    let width = p(DIALOG_WIDTH_PX)
        .min(window_size.width - p(32.0))
        .max(WIDTH.preferred_px(scale));
    let narrow = width < p(NARROW_DIALOG_PX);
    let height = p(DIALOG_HEIGHT_PX)
        .min(window_size.height - p(WINDOW_INSET_PX))
        .max(p(240.0));

    let help = &mut this.keyboard_shortcuts;
    if help.language != language {
        help.language = language;
        help.search_index.clear();
        help.rebuild_rows();
        if let Some(input) = &help.search_input {
            input.update(cx, |input, cx| {
                input.set_placeholder(search_placeholder(language), cx);
            });
        }
    }
    let estimated_row_height = p(ESTIMATED_ROW_HEIGHT);
    if help.estimated_row_height != estimated_row_height {
        help.estimated_row_height = estimated_row_height;
        let top = help.scroll.logical_scroll_top();
        help.scroll
            .reset_with_uniform_height(help.rows.len(), estimated_row_height);
        help.scroll.scroll_to(top);
    }
    let count = help
        .rows
        .iter()
        .filter(|row| matches!(row, HelpRow::Entry(_)))
        .count();
    let scroll = help.scroll.clone();
    let navigation_scroll = help.navigation_scroll.clone();
    let search_input = help.search_input.clone();
    let categories: Vec<_> = std::iter::once(None)
        .chain(help.categories.iter().cloned().map(Some))
        .enumerate()
        .map(|(index, group)| {
            let active = help.selected == group;
            let label = group
                .as_deref()
                .map(|group| help.category_label(group))
                .unwrap_or_else(|| language.text("All shortcuts", "所有快捷鍵"))
                .to_owned();
            components::Button::new(format!("shortcut_help_category_{index}"), label)
                .style(if active {
                    components::ButtonStyle::Subtle
                } else {
                    components::ButtonStyle::Transparent
                })
                .on_click(theme, cx, move |this, _, _, cx| {
                    let help = &mut this.keyboard_shortcuts;
                    help.selected = group.clone();
                    help.rebuild_rows();
                    cx.notify();
                })
                .debug_selector(move || format!("shortcut_help_category_{index}"))
                .when(!narrow, |button| button.w_full())
                .flex_shrink_0()
                .justify_start()
                .into_any_element()
        })
        .collect();

    // Rows are measured as they scroll in; a new width re-estimates the rest.
    let previous_width = scroll.viewport_bounds().size.width;
    let estimate_scroll = scroll.clone();
    let estimate_unmeasured_rows = gpui::canvas(
        move |_, _, _| {
            if estimate_scroll.viewport_bounds().size.width != previous_width {
                estimate_scroll
                    .clone()
                    .with_uniform_item_height(estimated_row_height);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();

    let search = div()
        .px_2()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w(px(0.0)).children(search_input))
        .child(
            div()
                .flex_none()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(match language {
                    Language::English if count == 1 => "1 shortcut".to_owned(),
                    Language::English => format!("{count} shortcuts"),
                    Language::TraditionalChinese => format!("{count} 個快捷鍵"),
                }),
        );
    let body = div()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .when(narrow, |body| body.flex_col())
        .child(
            div()
                .id("shortcut_help_navigation")
                .debug_selector(|| "shortcut_help_navigation".into())
                .flex()
                .gap(px(1.0))
                .flex_none()
                .min_h(px(0.0))
                .p_1()
                .map(|rail| {
                    if narrow {
                        let height = if height < p(340.0) { 38.0 } else { 72.0 };
                        rail.w_full()
                            .h(p(height))
                            .flex_wrap()
                            .content_start()
                            .border_b_1()
                    } else {
                        rail.flex_col().w(p(RAIL_WIDTH_PX)).border_r_1()
                    }
                })
                .border_color(theme.colors.stroke.default)
                .overflow_y_scroll()
                .track_scroll(&navigation_scroll)
                .children(categories),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .child(
                    div()
                        .id("shortcut_help_scroll")
                        .debug_selector(|| "shortcut_help_scroll".into())
                        .flex()
                        .flex_col()
                        .size_full()
                        .pr(Scrollbar::visible_gutter(
                            scroll.clone(),
                            ScrollbarAxis::Vertical,
                        ))
                        .child(rows(this, theme, scale, narrow, cx))
                        .child(estimate_unmeasured_rows),
                )
                .child(Scrollbar::new("shortcut_help_scrollbar", scroll).render(theme)),
        );
    let close = cancel_button_labeled(
        "shortcut_help_close",
        "shortcut_help_close_hint",
        language.text("Close", "關閉"),
        theme,
    )
    .on_click(theme, cx, |this, _, window, cx| {
        this.close_popover_and_restore_focus(window, cx);
    })
    .debug_selector(|| "shortcut_help_close".to_string());

    ConfirmDialog::new(language.text("Keyboard shortcuts", "鍵盤快捷鍵"), WIDTH)
        .section(search)
        .divider(theme)
        .section(body)
        .render(theme, div(), close, cx)
        .debug_selector(|| "keyboard_shortcuts_dialog".to_string())
        .w(width)
        .h(height)
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            if is_toggle(&event.keystroke) {
                cx.stop_propagation();
                this.close_popover_and_restore_focus(window, cx);
            }
        }))
}

#[cfg(test)]
impl PopoverHost {
    pub(in crate::view) fn keyboard_shortcuts_search_input(
        &self,
    ) -> Option<Entity<components::TextInput>> {
        self.keyboard_shortcuts.search_input.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_covers_documented_contexts_and_live_commands_on_both_platforms() {
        for is_macos in [false, true] {
            let entries = catalog(is_macos, &[]);
            assert!(entries.len() > 100, "all documented views must be included");
            for group in [
                "Window",
                "Repository & layout",
                "Text editing",
                "Terminal",
                "Diff & conflicts",
                "File explorer",
                "Pickers",
            ] {
                assert!(
                    entries.iter().any(|entry| entry.category == group),
                    "missing {group}"
                );
            }
            let key = if is_macos {
                "Cmd+Option+N"
            } else {
                "Ctrl+Alt+N"
            };
            assert!(entries.iter().any(|entry| entry.action == "Create branch"
                && entry.keys.iter().any(|value| value == key)));
            assert!(
                entries
                    .iter()
                    .any(|entry| entry.keys.iter().any(|value| value.ends_with("+/")))
            );
            assert!(
                !entries
                    .iter()
                    .any(|entry| entry.keys.iter().any(|value| value == "None"))
            );
        }
    }

    #[test]
    fn discard_and_duplicate_have_distinct_platform_shortcuts() {
        for is_macos in [false, true] {
            let entries = catalog(is_macos, &[]);
            let modifier = if is_macos { "Cmd" } else { "Ctrl" };
            let duplicate = format!("{modifier}+D");
            let discard = format!("{modifier}+U");
            let actions = |key: &str| {
                entries
                    .iter()
                    .filter(|entry| entry.keys.iter().any(|k| k == key))
                    .map(|entry| (entry.category.as_str(), entry.action.as_str()))
                    .collect::<Vec<_>>()
            };
            assert!(actions(&duplicate).contains(&("File explorer", "Duplicate")));
            assert!(
                !actions(&duplicate)
                    .iter()
                    .any(|(category, _)| *category == "Diff & conflicts"),
                "the adjacent key must not advertise a discard action"
            );
            assert!(
                actions(&discard).contains(&("Diff & conflicts", "Discard the file's changes"))
            );
            assert!(
                actions(&discard)
                    .contains(&("Diff & conflicts", "Unstage the current or selected files"))
            );
        }
    }

    #[test]
    fn reference_search_understands_printed_chords_and_exact_key_names() {
        for (is_macos, chords) in [
            (true, ["Cmd+U", "cmd-u", "Command-U", "⌘U"]),
            (false, ["Ctrl+U", "ctrl-u", "Control-U", "⌃U"]),
        ] {
            let entries = catalog(is_macos, &[]);
            let discard = entries
                .iter()
                .find(|entry| entry.action == "Discard the file's changes")
                .unwrap();
            let duplicate = entries
                .iter()
                .find(|entry| entry.action == "Duplicate")
                .unwrap();
            for chord in chords {
                assert!(discard.matches(chord, Language::English), "{chord}");
                assert!(
                    discard.matches(&format!("捨棄 {chord}"), Language::TraditionalChinese),
                    "{chord}"
                );
                assert!(!duplicate.matches(chord, Language::English), "{chord}");
            }
            for chord in if is_macos {
                ["Cmd-D", "⌘D"]
            } else {
                ["Ctrl-D", "⌃D"]
            } {
                assert!(
                    !discard.matches(chord, Language::TraditionalChinese),
                    "{chord}"
                );
                assert!(duplicate.matches(chord, Language::English), "{chord}");
            }
        }
    }

    #[test]
    fn shortcut_search_handles_modifier_order_symbols_and_numbered_tabs() {
        let entries = catalog(true, &[]);
        let matches = |action: &str, query: &str| {
            entries
                .iter()
                .any(|entry| entry.action == action && entry.matches(query, Language::English))
        };
        for chord in ["shift-cmd-p", "⇧⌘P", "cmd+shift", "⌘⇧"] {
            assert!(matches("Open the command palette", chord), "{chord}");
        }
        for digit in 1..=9 {
            assert!(matches(
                "Switch to repository tab 1–9",
                &format!("⌘{digit}")
            ));
        }
        assert!(!matches("Switch to repository tab 1–9", "cmd+0"));
        assert!(matches("Decrease UI scale", "Cmd--"));
        assert!(matches("Increase UI scale", "⌘+"));
        assert!(!matches("Increase UI scale", "Cmd--"));
        let index = SearchIndex {
            text: "cmd+d".into(),
            chords: vec!["cmd+down".into()],
        };
        assert!(!index.matches(&search_terms("Cmd+D")));
    }

    #[test]
    fn reference_search_matches_actions_modifiers_and_contexts() {
        let entries = catalog(true, &[]);
        let language = Language::English;
        assert!(
            entries
                .iter()
                .any(|entry| entry.matches("branch cmd", language))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.matches("file explorer rename", language))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.matches("terminal paste", language))
        );
        assert!(
            !entries
                .iter()
                .any(|entry| entry.matches("no-such-action-9382", language))
        );
        assert_eq!(doc_keys("Option-Cmd-V", true), vec!["Cmd+Option+V"]);
        assert_eq!(
            doc_keys("Option/Alt-Up, Option/Alt-Down", true),
            doc_keys("Option-Up, Option-Down", true)
        );
        assert_eq!(
            doc_keys("Option/Alt-Up, Option/Alt-Down", false),
            doc_keys("Alt-Up, Alt-Down", false)
        );
        assert_eq!(doc_keys("Cmd-,", true), vec!["Cmd+,"]);
        assert_eq!(doc_keys("Cmd-+ / Cmd-=", true), vec!["Cmd++", "Cmd+="]);
    }

    #[test]
    fn traditional_chinese_reference_covers_documented_groups_actions_and_notes() {
        let language = Language::TraditionalChinese;
        for is_macos in [false, true] {
            for entry in documented(SHORTCUTS, is_macos, false)
                .into_iter()
                .chain(documented(EXPLORER, is_macos, true))
            {
                assert_ne!(entry.category(language), entry.category, "{entry:?}");
                assert_ne!(entry.action(language), entry.action, "{entry:?}");
                if !entry.note.is_empty() {
                    assert_ne!(entry.note(language), entry.note, "{entry:?}");
                }
            }
        }
    }

    #[test]
    fn traditional_chinese_reference_search_accepts_both_languages_and_keeps_extension_titles() {
        let language = Language::TraditionalChinese;
        let extension = CommandEntry {
            id: "extension:example/copy",
            label: "Copy",
            shortcut: Shortcut::Platform {
                macos: "Cmd+Ctrl+Shift+F12",
                other: "Ctrl+Alt+Shift+F12",
            },
            category: "Example commands",
            requires_repo: false,
            keywords: "",
            needs: command_palette::Needs::Nothing,
        };
        let entries = catalog(true, &[extension]);
        let branch = entries
            .iter()
            .find(|entry| entry.action == "Create branch")
            .unwrap();
        assert_eq!(branch.category(language), "儲存庫與版面配置");
        assert_eq!(branch.action(language), "建立分支");
        assert!(branch.matches("branch cmd", language));
        assert!(branch.matches("建立分支對話框", language));
        assert!(branch.matches("儲存庫 branch 建立 cmd", language));
        assert!(!branch.matches("建立分支", Language::English));

        let extension = entries
            .iter()
            .find(|entry| entry.category == "Extensions")
            .unwrap();
        assert_eq!(extension.category(language), "擴充功能");
        assert_eq!(extension.action(language), "Copy");
        assert!(extension.matches("擴充功能 copy", language));
        assert!(!extension.matches("複製", language));
    }
}
