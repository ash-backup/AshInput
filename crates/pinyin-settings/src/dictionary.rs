//! Settings host bridge for `words.*`. Every command takes an explicit `account_id`.

use pinyin_profiles::{
    scan_google_pinyin_dictionary_reader, AccountId, DictionaryWordSource, Error, GooglePinyinEntry,
    GooglePinyinIssueKind, ProfileStore, UserWord, Word,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fs::OpenOptions,
    io::BufReader,
    path::PathBuf,
};
use uuid::Uuid;

const DEFAULT_WEIGHT: u8 = 50;
const PAGE_SIZE: usize = 50;

#[derive(Deserialize)]
struct Args<T> {
    account_id: AccountId,
    #[serde(flatten)]
    payload: T,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    query: String,
    #[serde(default)]
    page: usize,
}

#[derive(Deserialize)]
struct ClearTemporary {}

#[derive(Deserialize)]
struct Key {
    simplified: String,
    pinyin: String,
}

#[derive(Deserialize)]
struct WordInput {
    simplified: String,
    traditional: Option<String>,
    pinyin: String,
    #[serde(default = "default_weight")]
    weight: i64,
}

fn default_weight() -> i64 {
    DEFAULT_WEIGHT.into()
}

impl WordInput {
    fn validate(self) -> Result<UserWord, String> {
        if !(1..=100).contains(&self.weight) {
            return Err("词频必须是 1–100 的整数。".into());
        }
        let traditional = self.traditional.as_deref().unwrap_or(&self.simplified);
        let word = Word::new(&self.simplified, traditional, &self.pinyin).map_err(store_error)?;
        Ok(UserWord {
            manual_weight: false,
            word,
            weight: self.weight as u8,
        })
    }
}

#[derive(Deserialize)]
struct Save {
    word: WordInput,
}

#[derive(Deserialize)]
struct Replace {
    original: Key,
    word: WordInput,
}

#[derive(Deserialize)]
struct Toggle {
    enabled: bool,
}

#[derive(Deserialize)]
struct FileSelection {
    path: PathBuf,
}

#[derive(Deserialize)]
struct PreviewId {
    preview_id: Uuid,
}

fn args<T: DeserializeOwned>(value: Value) -> Result<Args<T>, String> {
    serde_json::from_value(value).map_err(|error| format!("词库请求参数无效：{error}"))
}

fn store_error(error: Error) -> String {
    match error {
        Error::Invalid("duplicate word and pinyin") => {
            "该词条和拼音已存在，可到用户词库编辑。".into()
        }
        Error::Invalid("word text") => "词须为 1–40 字，且不能包含控制字符。".into(),
        Error::Invalid("pinyin") => {
            "拼音按空格分隔，每音节 1–6 个字母，共不超过 64 个字母。".into()
        }
        Error::Invalid("temporary word not found") => "该临时词已处理，请刷新后重试。".into(),
        Error::Invalid("user word not found") => "该词条已变化，请刷新后重试。".into(),
        Error::Invalid("Google Pinyin dictionary encoding") => {
            "无法解码词库，请重选 GBK、UTF-8 或带 BOM 的 UTF-16 文本。".into()
        }
        Error::AccountNotFound(_) => "该目标账号已不存在，请重新选择。".into(),
        other => format!("词库操作失败：{other}"),
    }
}

/// Mount this handler for `words.*` in the settings host's command dispatcher.
pub fn handle(store: &ProfileStore, cmd: &str, value: Value) -> Result<Value, String> {
    match cmd {
        "words.list" => {
            let request = args::<List>(value)?;
            return list(store, request.account_id, &request.payload);
        }
        "words.add" => {
            let request = args::<Save>(value)?;
            store.save_dictionary_word(
                request.account_id,
                DictionaryWordSource::New,
                request.payload.word.validate()?,
            )
        }
        "words.edit" | "words.confirm_temporary" => {
            let request = args::<Replace>(value)?;
            let Key { simplified, pinyin } = &request.payload.original;
            let source = if cmd == "words.edit" {
                DictionaryWordSource::User { simplified, pinyin }
            } else {
                DictionaryWordSource::Temporary { simplified, pinyin }
            };
            store.save_dictionary_word(request.account_id, source, request.payload.word.validate()?)
        }
        "words.delete" | "words.ignore_temporary" | "words.delete_temporary" => {
            let request = args::<Key>(value)?;
            let Key { simplified, pinyin } = &request.payload;
            match cmd {
                "words.delete" => store.delete_user_word(request.account_id, simplified, pinyin),
                "words.ignore_temporary" => {
                    store.ignore_temporary_word(request.account_id, simplified, pinyin)
                }
                _ => store.delete_temporary_word(request.account_id, simplified, pinyin),
            }
        }
        "words.clear_temporary" => {
            let request = args::<ClearTemporary>(value)?;
            store.clear_temporary_words(request.account_id)
        }
        "words.set_learning" | "words.set_collection" => {
            let request = args::<Toggle>(value)?;
            store.update_profile(request.account_id, |data| {
                if cmd == "words.set_learning" {
                    data.input.learning = request.payload.enabled;
                } else {
                    data.input.collect_temporary_words = request.payload.enabled;
                }
                Ok(())
            })
        }
        _ => return Err(format!("未知词库命令：{cmd}")),
    }
    .map_err(store_error)?;
    Ok(json!({ "ok": true }))
}

fn pinyin_query(pinyin: &str) -> String {
    pinyin
        .to_lowercase()
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '\'')
        .map(|ch| if ch == 'ü' { 'v' } else { ch })
        .collect()
}

fn list(store: &ProfileStore, id: AccountId, request: &List) -> Result<Value, String> {
    let snapshot = store.snapshot().map_err(store_error)?;
    let profile = snapshot
        .account(id)
        .ok_or_else(|| store_error(Error::AccountNotFound(id)))?;
    let query = request.query.trim().to_lowercase();
    let pinyin = pinyin_query(&query);
    let mut words: Vec<_> = profile
        .data
        .user_words
        .iter()
        .filter(|item| {
            query.is_empty()
                || item.word.simplified.to_lowercase().contains(&query)
                || item.word.traditional.to_lowercase().contains(&query)
                || (!pinyin.is_empty() && pinyin_query(&item.word.pinyin).contains(&pinyin))
        })
        .collect();
    words.sort_by_key(|item| Reverse(item.weight));
    let pages = words.len().div_ceil(PAGE_SIZE).max(1);
    let page = request.page.min(pages - 1);
    let start = page * PAGE_SIZE;
    let accounts: Vec<_> = snapshot
        .accounts
        .iter()
        .map(|p| json!({ "id": p.id, "name": p.name }))
        .collect();
    Ok(json!({
        "account_id": id,
        "account_name": profile.name,
        "active_account_id": snapshot.current,
        "accounts": accounts,
        "user_words": &words[start..(start + PAGE_SIZE).min(words.len())],
        "page": page,
        "pages": pages,
        "total_user_words": profile.data.user_words.len(),
        "temporary_words": profile.data.temporary_words,
        "learning": profile.data.input.learning,
        "collection": profile.data.input.collect_temporary_words
    }))
}

#[derive(Clone, Serialize)]
struct Detail {
    line: usize,
    label: String,
}

#[derive(Clone, Default, Serialize)]
struct Rows {
    count: usize,
    details: Vec<Detail>,
}

impl Rows {
    fn push(&mut self, line: usize, label: impl FnOnce() -> String) {
        self.count += 1;
        if self.details.len() < 3 {
            self.details.push(Detail {
                line,
                label: label(),
            });
        }
    }
}

struct Plan {
    target: AccountId,
    target_name: String,
    expected_words: Vec<UserWord>,
    additions: Vec<UserWord>,
    added: Rows,
    duplicate: Rows,
    invalid: Rows,
}

impl Plan {
    fn preview(&self, id: Uuid, file_name: &str, status: &str) -> Value {
        json!({
            "status": status,
            "preview_id": id,
            "account_id": self.target,
            "account_name": self.target_name,
            "file_name": file_name,
            "added": self.added,
            "duplicate": self.duplicate,
            "invalid": self.invalid,
            "can_confirm": !self.additions.is_empty()
        })
    }
}

fn preview_plan(store: &ProfileStore, target: AccountId, source: &Source) -> pinyin_profiles::Result<Plan> {
    let snapshot = store.snapshot()?;
    let profile = snapshot
        .account(target)
        .ok_or(Error::AccountNotFound(target))?;
    let words = &profile.data.user_words;
    let known: HashSet<_> = words
        .iter()
        .map(|item| (item.word.simplified.as_str(), item.word.pinyin.as_str()))
        .collect();
    // If another caller stored different weights by reading, use the first stored reading.
    let mut weights = HashMap::new();
    for item in words {
        weights
            .entry(item.word.simplified.as_str())
            .or_insert(item.weight);
    }
    let mut plan = Plan {
        target,
        target_name: profile.name.clone(),
        expected_words: words.clone(),
        additions: Vec::new(),
        added: Rows::default(),
        duplicate: Rows::default(),
        invalid: source.invalid.clone(),
    };
    let mut seen = HashSet::new();
    for entry in &source.entries {
        let word = entry.user_word.word.simplified.as_str();
        let pinyin = entry.user_word.word.pinyin.as_str();
        let existing = known.contains(&(word, pinyin));
        if existing || !seen.insert((word, pinyin)) {
            plan.duplicate.push(entry.line, || {
                let reason = if existing { "目标词库已有" } else { "文件内重复" };
                format!("{word} · {pinyin}（{reason}）")
            });
        } else {
            plan.added.push(entry.line, || format!("{word} · {pinyin}"));
            let mut item = entry.user_word.clone();
            item.weight = weights.get(word).copied().unwrap_or_else(|| {
                if entry.source_frequency.is_some() { item.weight } else { DEFAULT_WEIGHT }
            });
            plan.additions.push(item);
        }
    }
    Ok(plan)
}

#[derive(Default)]
struct Source {
    entries: Vec<GooglePinyinEntry>,
    invalid: Rows,
}

struct Draft {
    id: Uuid,
    file_name: String,
    source: Source,
    plan: Plan,
}

/// One import preview belongs to the settings window's background dispatcher.
#[derive(Default)]
pub struct Imports {
    draft: Option<Draft>,
}

impl Imports {
    pub fn handle(
        &mut self,
        store: &ProfileStore,
        cmd: &str,
        value: Value,
        progress: impl FnOnce(),
    ) -> Result<Value, String> {
        if cmd == "words.google.preview" {
            self.draft = None;
            let request = args::<FileSelection>(value)?;
            return self.preview(store, request.account_id, request.payload.path, progress);
        }
        let request = args::<PreviewId>(value)?;
        let account = request.account_id;
        let id = request.payload.preview_id;
        let matching = self.draft.as_ref().filter(|draft| draft.id == id);
        if cmd == "words.google.cancel" {
            if matching.is_some_and(|draft| draft.plan.target == account) {
                self.draft = None;
            }
            return Ok(json!({ "status": "cancelled" }));
        }
        let draft = matching.ok_or("导入预览已失效，请重新选择文件。")?;
        match cmd {
            "words.google.retarget" => {
                let mut draft = self.draft.take().expect("matched draft");
                draft.plan = preview_plan(store, account, &draft.source).map_err(store_error)?;
                draft.id = Uuid::new_v4();
                let response = draft.plan.preview(draft.id, &draft.file_name, "preview");
                self.draft = Some(draft);
                Ok(response)
            }
            "words.google.confirm" if draft.plan.target == account => self.confirm(store, account),
            "words.google.confirm" => Err("目标账号与导入预览不一致，请重新预览。".into()),
            _ => Err(format!("未知词库命令：{cmd}")),
        }
    }

    fn preview(
        &mut self,
        store: &ProfileStore,
        target: AccountId,
        path: PathBuf,
        progress: impl FnOnce(),
    ) -> Result<Value, String> {
        if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
            ext.eq_ignore_ascii_case("txt") || ext.eq_ignore_ascii_case("dic")
        }) {
            return Err("请选择 .txt 或 .dic 用户词典。".into());
        }
        let file_name = path.file_name().ok_or("无法读取词库文件名。")?;
        let file_name = file_name.to_string_lossy().into_owned();
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // The scanner validates the encoding and then rewinds to parse rows.
            options.share_mode(1);
        }
        let file = options.open(&path).map_err(|error| format!("无法读取词库文件：{error}"))?;
        let mut source = Source::default();
        let mut progress = Some(progress);
        scan_google_pinyin_dictionary_reader(BufReader::new(file), |parsed| {
            if let Some(analysing) = progress.take() {
                analysing();
            }
            match parsed {
                Ok(entry) => source.entries.push(entry),
                Err(issue) => source.invalid.push(issue.line, || match issue.kind {
                    GooglePinyinIssueKind::MissingPinyin => "缺少拼音".into(),
                    GooglePinyinIssueKind::InvalidFrequency => "源词频格式无效".into(),
                    GooglePinyinIssueKind::InvalidWordOrPinyin => "词条或拼音格式不符".into(),
                }),
            }
        })
        .map_err(store_error)?;
        if let Some(analysing) = progress {
            analysing();
        }
        let plan = preview_plan(store, target, &source).map_err(store_error)?;
        let id = Uuid::new_v4();
        let response = plan.preview(id, &file_name, "preview");
        self.draft = Some(Draft { id, file_name, source, plan });
        Ok(response)
    }

    fn confirm(&mut self, store: &ProfileStore, account: AccountId) -> Result<Value, String> {
        let draft = self.draft.as_mut().expect("matched draft");
        let plan = &draft.plan;
        if plan.additions.is_empty() {
            return Err("没有可新增的词条，请更换文件或目标账号。".into());
        }
        let written = store.append_user_words_if_current(
            account, &plan.target_name, &plan.expected_words, &plan.additions,
        );
        match written {
            Err(Error::AccountNotFound(_)) => {
                self.draft = None;
                return Ok(json!({ "status": "expired", "message": "目标账号已不存在，请重新选择文件。" }));
            }
            Err(error) => return Err(store_error(error)),
            Ok(false) => {
                draft.plan = match preview_plan(store, account, &draft.source) {
                    Err(Error::AccountNotFound(_)) => {
                        self.draft = None;
                        return Ok(json!({ "status": "expired", "message": "目标账号已不存在，请重新选择文件。" }));
                    }
                    result => result.map_err(store_error)?,
                };
                draft.id = Uuid::new_v4();
                return Ok(draft.plan.preview(draft.id, &draft.file_name, "refreshed"));
            }
            Ok(true) => {}
        }
        let response = json!({
            "status": "imported",
            "account_id": account,
            "account_name": plan.target_name,
            "added": plan.additions.len(),
            "duplicate": plan.duplicate.count,
            "invalid": plan.invalid.count
        });
        self.draft = None;
        Ok(response)
    }
}

#[cfg(test)]
mod tests;
