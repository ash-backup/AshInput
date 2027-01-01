use std::fs::File;
use std::path::{Path, PathBuf};

use pinyin_profiles::{AccountId, ExportSections, ImportPreview, ProfileStore};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

pub(crate) type ReplyValue = Result<Value, String>;
type Patch = Map<String, Value>;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FileKind {
    Config,
    Google,
}

pub(crate) trait FileDialogs {
    fn open(&self, kind: FileKind) -> Result<Option<PathBuf>, String>;
    fn save_config(&self) -> Result<Option<PathBuf>, String>;
}

pub(crate) fn open_file(files: &dyn FileDialogs, args: Value) -> ReplyValue {
    let OpenFile { kind } = decode(args)?;
    serde_json::to_value(files.open(kind)?).map_err(|error| error.to_string())
}

#[derive(Default)]
pub(crate) struct Accounts {
    preview: Option<(Uuid, ImportPreview)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    account_id: AccountId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    account_id: AccountId,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsPatch {
    account_id: AccountId,
    patch: Patch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupDraft {
    account_id: AccountId,
    name: String,
    input: Patch,
    appearance: Patch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenFile {
    kind: FileKind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigPath {
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportConfig {
    preview_id: Uuid,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigPreviewId {
    preview_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportConfig {
    account_id: AccountId,
    sections: ConfigSections,
}

pub(crate) fn select_export(files: &dyn FileDialogs, args: &Value) -> Result<Option<PathBuf>, String> {
    let request: ExportConfig = serde_json::from_value(args.clone())
        .map_err(|error| format!("命令参数无效：{error}"))?;
    let sections = request.sections;
    if !(sections.settings || sections.shortcuts || sections.user_words || sections.learned_frequencies) {
        return Err(profile_error(pinyin_profiles::Error::Invalid("export sections")));
    }
    files.save_config()
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ConfigSections {
    settings: bool,
    shortcuts: bool,
    user_words: bool,
    #[serde(default)]
    learned_frequencies: bool,
}

impl From<ConfigSections> for ExportSections {
    fn from(sections: ConfigSections) -> Self {
        Self {
            settings: sections.settings,
            shortcuts: sections.shortcuts,
            user_words: sections.user_words,
            learned_frequencies: sections.learned_frequencies,
        }
    }
}

impl From<ExportSections> for ConfigSections {
    fn from(sections: ExportSections) -> Self {
        Self {
            settings: sections.settings,
            shortcuts: sections.shortcuts,
            user_words: sections.user_words,
            learned_frequencies: sections.learned_frequencies,
        }
    }
}

impl Accounts {
    pub(crate) fn handle(
        &mut self,
        store: &ProfileStore,
        cmd: &str,
        args: Value,
        save_path: Option<&Path>,
    ) -> ReplyValue {
        match cmd {
            "state" => {}
            "account.create" => {
                let Name { name } = decode(args)?;
                store.create_account(&name).map_err(profile_error)?;
            }
            "account.rename" => {
                let Rename { account_id, name } = decode(args)?;
                store
                    .rename_account(account_id, &name)
                    .map_err(profile_error)?;
            }
            "account.delete" => {
                let Account { account_id } = decode(args)?;
                store.delete_account(account_id).map_err(profile_error)?;
            }
            "account.switch" => {
                let Account { account_id } = decode(args)?;
                store.switch_account(account_id).map_err(profile_error)?;
            }
            "account.default" => {
                let Account { account_id } = decode(args)?;
                store
                    .set_default_account(account_id)
                    .map_err(profile_error)?;
            }
            "settings.input" | "settings.appearance" => {
                let SettingsPatch { account_id, patch } = decode(args)?;
                store
                    .update_profile(account_id, |data| {
                        if cmd == "settings.input" {
                            let english = data.input.english;
                            let explicit_punctuation = patch.contains_key("western_punctuation");
                            apply_patch(&mut data.input, patch)?;
                            if !explicit_punctuation && data.input.punctuation_follows_language && english != data.input.english {
                                data.input.western_punctuation = data.input.english;
                            }
                            Ok(())
                        } else {
                            apply_patch(&mut data.appearance, patch)
                        }
                    })
                    .map_err(profile_error)?;
            }
            "settings.shortcuts" => {
                let SettingsPatch { account_id, patch } = decode(args)?;
                // Both a single binding and the full defaults patch use one account write.
                store
                    .update_profile(account_id, |data| apply_patch(&mut data.shortcuts, patch))
                    .map_err(profile_error)?;
            }
            "wizard.finish" => {
                let SetupDraft {
                    account_id,
                    name,
                    input,
                    appearance,
                } = decode(args)?;
                store
                    .finish_setup(account_id, &name, |saved_input, saved_appearance| {
                        apply_patch(saved_input, input)?;
                        apply_patch(saved_appearance, appearance)
                    })
                    .map_err(profile_error)?;
            }
            "wizard.skip" => {
                let Account { account_id } = decode(args)?;
                store.skip_setup(account_id).map_err(profile_error)?;
            }
            "config.preview" => {
                let ConfigPath { path } = decode(args)?;
                self.preview = None;
                let file = File::open(&path).map_err(|error| format!("无法读取配置文件：{error}"))?;
                let preview = ProfileStore::preview_import_reader(file).map_err(profile_error)?;
                let preview_id = Uuid::new_v4();
                let summary = json!({
                    "preview_id": preview_id,
                    "source_name": preview.source_name(),
                    "sections": ConfigSections::from(preview.sections()),
                    "user_word_count": preview.user_word_count(),
                });
                self.preview = Some((preview_id, preview));
                return Ok(summary);
            }
            "config.cancel" => {
                let ConfigPreviewId { preview_id } = decode(args)?;
                if self.preview.as_ref().is_some_and(|(id, _)| *id == preview_id) {
                    self.preview = None;
                }
                return Ok(Value::Null);
            }
            "config.import" => {
                let ImportConfig { preview_id, name } = decode(args)?;
                let (_, preview) = self
                    .preview
                    .as_ref()
                    .filter(|(id, _)| *id == preview_id)
                    .ok_or("配置预览已失效，请重新选择文件。")?;
                store
                    .import_account(preview, &name)
                    .map_err(profile_error)?;
                self.preview = None;
            }
            "config.export" => {
                let ExportConfig {
                    account_id,
                    sections,
                } = decode(args)?;
                let path = save_path.ok_or("请选择配置文件的保存位置。")?;
                write_config(store, account_id, sections.into(), path)?;
                return serde_json::to_value(path).map_err(|error| error.to_string());
            }
            _ => return Err(format!("未知设置命令：{cmd}")),
        }
        state(store)
    }
}

fn state(store: &ProfileStore) -> ReplyValue {
    let snapshot = store.snapshot().map_err(profile_error)?;
    let accounts: Vec<_> = snapshot.accounts.iter().map(|profile| json!({
        "id": profile.id,
        "name": profile.name,
        "data": {
            "input": profile.data.input,
            "appearance": profile.data.appearance,
            "shortcuts": profile.data.shortcuts,
            "temporary_word_count": profile.data.temporary_words.len(),
        },
    })).collect();
    Ok(json!({
        "current": snapshot.current,
        "default": snapshot.default,
        "accounts": accounts,
        "needs_setup": snapshot.needs_setup,
    }))
}

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|error| format!("命令参数无效：{error}"))
}

fn apply_patch<T: Serialize + DeserializeOwned>(
    settings: &mut T,
    patch: Patch,
) -> pinyin_profiles::Result<()> {
    let Value::Object(mut fields) = serde_json::to_value(&*settings)? else {
        return Err(pinyin_profiles::Error::Invalid("settings patch"));
    };
    fields.extend(patch);
    *settings = serde_json::from_value(Value::Object(fields))?;
    Ok(())
}

fn profile_error(error: pinyin_profiles::Error) -> String {
    use pinyin_profiles::Error;
    match error {
        Error::DuplicateName => "该账号名称已存在".into(),
        Error::LastAccount => "至少须保留一个账号".into(),
        Error::Invalid("account name") => "账号名称须为 1–16 个字符".into(),
        Error::Invalid("appearance") => "候选字号或数量超出范围".into(),
        Error::InvalidShortcut { action, chord } => {
            format!("「{}」不支持快捷键 {chord:?}。", shortcut_label(action))
        }
        Error::ShortcutConflict {
            first,
            second,
            chord,
        } => {
            format!(
                "{chord} 同时用于『{}』和『{}』，请更换按键。",
                shortcut_label(first),
                shortcut_label(second)
            )
        }
        Error::Invalid("export sections") => "请至少选择一项配置内容".into(),
        _ => format!("账号配置操作失败：{error}"),
    }
}

fn shortcut_label(action: &str) -> &str {
    match action {
        "toggle_language" => "切换中英文",
        "toggle_punctuation" => "切换中英文标点",
        "toggle_script" => "切换简繁体",
        "toggle_width" => "切换半角／全角",
        "switch_account" => "快速切换账号",
        "rare_character" => "生僻字模式",
        "symbols" => "符号面板",
        "handwriting" => "手写匹配",
        "candidate_page_up" => "上一页",
        "candidate_page_down" => "下一页",
        "dismiss_association" => "拒绝联想",
        _ => action,
    }
}

fn write_config(store: &ProfileStore, account: AccountId, sections: ExportSections, path: &Path) -> Result<(), String> {
    let save_error = |error| format!("无法保存配置文件：{error}");
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(directory).map_err(save_error)?;
    store.export_account_to_writer(account, sections, staged.as_file_mut()).map_err(profile_error)?;
    staged.as_file().sync_all().map_err(save_error)?;
    staged.persist(path).map_err(|error| save_error(error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use pinyin_profiles::Shortcuts;

    use super::*;

    fn paging_patch(up: &str, down: &str) -> Value {
        json!({"candidate_page_up": up, "candidate_page_down": down})
    }

    fn shortcuts_for(state: &Value, id: AccountId) -> &Value {
        let id = json!(id);
        let account = state["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|account| account["id"] == id)
            .unwrap();
        &account["data"]["shortcuts"]
    }

    #[test]
    fn candidate_paging_requests_validate_and_commit_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let store = ProfileStore::open(root).unwrap();
        let original = store.snapshot().unwrap().current;
        let work = store.create_account("工作").unwrap();
        let mut accounts = Accounts::default();
        let mut save = |id, patch| {
            accounts.handle(
                &store,
                "settings.shortcuts",
                json!({"account_id": id, "patch": patch}),
                None,
            )
        };
        let slots = || {
            ["profiles-a.json", "profiles-b.json"].map(|name| fs::read(root.join(name)).unwrap())
        };
        let reopen = || ProfileStore::open(root).unwrap().snapshot().unwrap();
        let defaults = json!(Shortcuts::default());
        let mut expected = json!({
            "toggle_language": null, "toggle_punctuation": "Alt + X",
            "toggle_script": "Ctrl + 2", "toggle_width": "Alt + W", "switch_account": "Ctrl + Shift + .",
            "rare_character": "Alt + Shift + 7", "symbols": "Ctrl + Alt + J", "handwriting": "Ctrl + Alt + H",
            "candidate_page_up": "Alt + Shift + .", "candidate_page_down": "PageUp",
            "dismiss_association": null,
        });
        save(work, expected.clone()).unwrap();

        let conflict = save(work, json!({"candidate_page_up": "Ctrl + Alt + J"})).unwrap_err();
        assert_eq!(
            conflict,
            "Ctrl + Alt + J 同时用于『符号面板』和『上一页』，请更换按键。"
        );

        for (up, down) in [("-", "="), (",", "."), ("ArrowLeft", "ArrowRight")] {
            let before = slots();
            let reply = save(work, paging_patch(up, down)).unwrap();
            let after = slots();
            assert_eq!(before.iter().zip(&after).filter(|(a, b)| a != b).count(), 1);
            expected["candidate_page_up"] = json!(up);
            expected["candidate_page_down"] = json!(down);
            assert_eq!(shortcuts_for(&reply, work), &expected);
            assert_eq!(shortcuts_for(&reply, original), &defaults);
            assert_eq!(reply["current"], json!(original));
        }

        // Swapping the pair would conflict if either field were applied on its own.
        let before = slots();
        for action in [
            "toggle_language",
            "toggle_punctuation",
            "toggle_script",
            "toggle_width",
            "switch_account",
            "rare_character",
            "symbols",
            "handwriting",
            "dismiss_association",
        ] {
            for key in ["-", "=", ",", ".", "ArrowLeft", "ArrowRight"] {
                let error = save(work, json!({(action): key})).unwrap_err();
                assert_eq!(
                    error,
                    format!("「{}」不支持快捷键 {key:?}。", shortcut_label(action))
                );
            }
        }
        let conflict = save(work, paging_patch("ArrowRight", "ArrowRight")).unwrap_err();
        assert_eq!(
            conflict,
            "ArrowRight 同时用于『上一页』和『下一页』，请更换按键。"
        );
        let swapped = paging_patch("ArrowRight", "ArrowLeft");
        let pending = root.join("profiles.pending");
        fs::create_dir(&pending).unwrap();
        assert!(save(work, swapped.clone())
            .unwrap_err()
            .contains("profile I/O"));
        assert_eq!(slots(), before);
        assert_eq!(
            json!(reopen().account(work).unwrap().data.shortcuts),
            expected
        );
        fs::remove_dir(pending).unwrap();
        let reply = save(work, swapped.clone()).unwrap();
        expected["candidate_page_up"] = swapped["candidate_page_up"].clone();
        expected["candidate_page_down"] = swapped["candidate_page_down"].clone();
        assert_eq!(shortcuts_for(&reply, work), &expected);
        assert_eq!(
            json!(reopen().account(work).unwrap().data.shortcuts),
            expected
        );

        let mut original_shortcuts = defaults.clone();
        original_shortcuts["candidate_page_up"] = swapped["candidate_page_up"].clone();
        original_shortcuts["candidate_page_down"] = swapped["candidate_page_down"].clone();
        let reply = save(original, swapped).unwrap();
        assert_eq!(shortcuts_for(&reply, work), &expected);
        assert_eq!(shortcuts_for(&reply, original), &original_shortcuts);
        let before = slots();
        let reply = save(work, defaults.clone()).unwrap();
        let after = slots();
        assert_eq!(before.iter().zip(&after).filter(|(a, b)| a != b).count(), 1);
        assert_eq!(shortcuts_for(&reply, work), &defaults);
        let restored = reopen();
        assert_eq!(
            restored.account(work).unwrap().data.shortcuts,
            Shortcuts::default()
        );
        assert_eq!(
            json!(restored.account(original).unwrap().data.shortcuts),
            original_shortcuts
        );
    }

    #[test]
    fn candidate_paging_requests_round_trip_new_and_legacy_configs() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let store = ProfileStore::open(root).unwrap();
        let source = store.snapshot().unwrap().current;
        let path = root.join("config.json");
        let mut accounts = Accounts::default();
        let mut request = |cmd, args| accounts.handle(&store, cmd, args, Some(&path)).unwrap();

        let saved = request(
            "settings.shortcuts",
            json!({
                "account_id": source,
                "patch": {
                    "toggle_language": null, "toggle_width": "Ctrl + W", "symbols": "Shift", "handwriting": "Ctrl + Alt + H",
                    "candidate_page_up": null, "candidate_page_down": ".", "dismiss_association": null,
                },
            }),
        );
        let expected = shortcuts_for(&saved, source);
        let export_args = |account| {
            json!({
                "account_id": account,
                "sections": {"settings": false, "shortcuts": true, "user_words": false},
            })
        };
        assert_eq!(request("config.export", export_args(source)), json!(path));
        let read_export = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
        let mut export = read_export();
        assert_eq!(&export["shortcuts"], expected);
        assert_eq!(export["shortcuts"].as_object().unwrap().len(), 11);
        assert!(export["shortcuts"]["candidate_page_up"].is_null());
        assert_eq!(export["shortcuts"]["candidate_page_down"], ".");
        assert!(export["shortcuts"]["dismiss_association"].is_null());

        let preview = request("config.preview", json!({"path": path}));
        let imported = request("config.import", json!({"preview_id": preview["preview_id"], "name": "新配置"}));
        let imported_id: AccountId = serde_json::from_value(imported["current"].clone()).unwrap();
        assert_eq!(shortcuts_for(&imported, imported_id), expected);

        let fields = export["shortcuts"].as_object_mut().unwrap();
        for key in [
            "candidate_page_up",
            "candidate_page_down",
            "dismiss_association",
            "toggle_width",
            "handwriting",
        ] {
            assert!(fields.remove(key).is_some());
        }
        fs::write(&path, serde_json::to_vec(&export).unwrap()).unwrap();
        let preview = request("config.preview", json!({"path": path}));
        let imported = request("config.import", json!({"preview_id": preview["preview_id"], "name": "旧配置"}));
        let legacy_id: AccountId = serde_json::from_value(imported["current"].clone()).unwrap();
        let mut legacy_expected = expected.clone();
        legacy_expected["candidate_page_up"] = json!("PageUp");
        legacy_expected["candidate_page_down"] = json!("PageDown");
        legacy_expected["dismiss_association"] = json!("Space");
        legacy_expected["toggle_width"] = Value::Null;
        legacy_expected["handwriting"] = Value::Null;
        assert_eq!(shortcuts_for(&imported, legacy_id), &legacy_expected);

        for (id, shortcuts) in [(imported_id, expected), (legacy_id, &legacy_expected)] {
            request("config.export", export_args(id));
            assert_eq!(&read_export()["shortcuts"], shortcuts);
        }
    }
}
