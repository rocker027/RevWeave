use crate::localization::Language;
use gitcomet_ui_kit::components::QuickSearchStatus;
use gpui::{App, SharedString};

pub fn quick_search_label(status: QuickSearchStatus, cx: &App) -> SharedString {
    if Language::current(cx) == Language::English {
        return status.label();
    }

    use QuickSearchStatus::*;
    match status {
        Empty => status.label(),
        NoMatches => "查無結果".into(),
        InvalidRegex => "正規式無效".into(),
        Searching => "搜尋中…".into(),
        Failed => "搜尋失敗".into(),
        Position {
            current: Some(_), ..
        } => status.label(),
        Position {
            current: None,
            total,
            complete,
        } => {
            let more = if complete { "" } else { "+" };
            format!("{total}{more} 筆").into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use QuickSearchStatus::*;

    #[gpui::test]
    fn quick_search_status_text_follows_the_host_language(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            let position = |current, total, complete| Position {
                current,
                total,
                complete,
            };
            for (status, chinese) in [
                (Empty, ""),
                (NoMatches, "查無結果"),
                (InvalidRegex, "正規式無效"),
                (Searching, "搜尋中…"),
                (Failed, "搜尋失敗"),
                (position(Some(0), 1, true), "1/1"),
                (position(Some(2), 7, false), "3/7+"),
                (position(None, 1, true), "1 筆"),
                (position(None, 12, true), "12 筆"),
                (position(None, 12, false), "12+ 筆"),
            ] {
                app.set_global(Language::TraditionalChinese);
                assert_eq!(quick_search_label(status, app).as_ref(), chinese);
                app.set_global(Language::English);
                assert_eq!(quick_search_label(status, app), status.label());
            }
        });
    }
}
