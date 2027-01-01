mod language_bar;
mod launch;
mod popup;

pub(crate) use language_bar::{Click, LanguageBar};
pub(crate) use launch::SettingsPage;
pub(crate) use popup::{choose, report_error, Anchor};
pub(crate) use status_poll::{moving_window, StatusPoll};
#[cfg(test)]
pub(crate) use status_poll::TEST_MOVING;

mod status_poll;

use crate::session::UiAction;
use crate::shortcut::Bindings;
use pinyin_profiles::Profile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Account,
    Language,
    Punctuation,
    Script,
    Rare,
    Handwriting,
    Symbols,
    Pending,
    Settings,
}

impl Action {
    pub fn ui_action(self) -> Option<UiAction> {
        match self {
            Self::Account => Some(UiAction::Accounts),
            Self::Language => Some(UiAction::ToggleLanguage),
            Self::Punctuation => Some(UiAction::TogglePunctuation),
            Self::Script => Some(UiAction::ToggleScript),
            Self::Rare => Some(UiAction::ToggleRareCharacter),
            Self::Handwriting => Some(UiAction::Handwriting),
            Self::Symbols => Some(UiAction::Symbols),
            _ => None,
        }
    }

    pub fn settings_page(self) -> Option<SettingsPage> {
        match self {
            Self::Account => Some(SettingsPage::AccountPicker),
            Self::Pending => Some(SettingsPage::Pending),
            Self::Settings => Some(SettingsPage::Settings),
            _ => None,
        }
    }

    pub fn requires_editor(self) -> bool {
        self.settings_page().is_none()
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Modes {
    pub english: bool,
    pub western_punctuation: bool,
    pub traditional: bool,
    pub rare: bool,
}

#[derive(Default)]
pub(crate) struct MenuState {
    pub editable: bool,
    pub account: Option<Profile>,
    pub modes: Modes,
    pub bindings: Option<Bindings>,
}

pub(crate) const FOCUS_HINT: &str = "请先将光标移入可编辑区域";

#[derive(Debug)]
enum Row {
    Item {
        action: Action,
        label: String,
        shortcut: Option<String>,
        selected: Option<&'static str>,
        enabled: bool,
    },
    Separator,
    Hint,
}

impl MenuState {
    fn rows(&self) -> Vec<Row> {
        use Action::*;
        let account = self.account.as_ref();
        let modes = self.modes;
        let item = |action: Action, label: String, selected| Row::Item {
            action,
            label,
            selected,
            shortcut: self
                .bindings
                .as_ref()
                .zip(action.ui_action())
                .and_then(|(bindings, action)| bindings.label(&action)),
            enabled: self.editable || !action.requires_editor(),
        };
        let account_label = account.map_or_else(
            || "当前账号 ›".to_owned(),
            |profile| format!("当前账号 · {} ›", profile.name),
        );
        let pending = account.map_or(0, |profile| profile.data.temporary_words.len());
        let mut rows = vec![
            item(Account, account_label, None),
            item(
                Language,
                "中文 / 英文".into(),
                Some(if modes.english { "英文" } else { "中文" }),
            ),
            item(
                Punctuation,
                "中文标点 / 英文标点".into(),
                Some(if modes.western_punctuation {
                    "英文标点"
                } else {
                    "中文标点"
                }),
            ),
            item(
                Script,
                "简体 / 繁体".into(),
                Some(if modes.traditional {
                    "繁体"
                } else {
                    "简体"
                }),
            ),
            Row::Separator,
            item(Rare, "生僻字".into(), modes.rare.then_some("")),
            item(Handwriting, "手写匹配".into(), None),
            item(Symbols, "符号面板".into(), None),
        ];
        if !self.editable {
            rows.push(Row::Hint);
        }
        rows.extend([
            item(Pending, format!("临时词库 ({pending})"), None),
            item(Settings, "设置中心".into(), None),
        ]);
        rows
    }
}

#[cfg(test)]
mod tests;
