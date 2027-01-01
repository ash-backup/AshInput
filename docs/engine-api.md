# pinyin-engine 会话契约

平台每个输入上下文持有一个 `Engine`。库名为 `pinyin_engine`，依赖本地 `pinyin-matcher` 和 `pinyin-components`。宿主负责焦点、系统快捷键、候选窗及账号持久化。切换账号时先结束原组合，保存原账号快照，再给新会话装入对应设置和快照。

## Rust 公共接口

下列为签名摘要。全部数据结构的字段均公开，支持 Clone、Debug、PartialEq 和 Eq。

```rust
pub use pinyin_matcher::{Entry, MatchOptions};
pub type FrequencySnapshot = std::collections::BTreeMap<String, i32>;

pub struct Settings {
    pub english: bool,
    pub western_punctuation: bool,
    pub punctuation_follows_language: bool,
    pub traditional: bool,
    pub learning: bool,
    pub associations: bool,
    pub candidate_limit: usize,
    pub match_options: MatchOptions,
}

pub enum KeyEvent {
    Char(char), Space, Enter, Backspace, Escape, Select(usize),
    ToggleLanguage, TogglePunctuation, ToggleScript, ToggleRareCharacter,
    InsertSymbol(String),
}

pub enum CandidateKind { Pinyin, Association, RareCharacter }

pub struct Candidate {
    pub text: String,
    pub entry: Entry,
    pub kind: CandidateKind,
}

pub struct Preedit {
    pub raw: String,
    pub candidates: Vec<Candidate>,
}

pub struct KeyResult {
    pub handled: bool,
    pub commit: Option<String>,
    pub preedit: Preedit,
}

pub struct CommitInfo {
    pub new_word: Option<Entry>,
    pub learned_word: Option<String>,
}

impl Engine {
    pub fn new(entries: Vec<Entry>) -> Self;
    pub fn from_tsv(tsv: &str) -> std::io::Result<Self>;
    pub fn load_default() -> std::io::Result<Self>;
    pub fn load_with_entries(extra: Vec<Entry>) -> std::io::Result<Self>;
    pub fn new_session(&self) -> Self;
    pub fn settings(&self) -> &Settings;
    pub fn set_settings(&mut self, settings: Settings);
    pub fn handle_key(&mut self, key: KeyEvent) -> KeyResult;
    pub fn preedit(&self) -> Preedit;
    pub fn rare_active(&self) -> bool;
    pub fn take_commit_info(&mut self) -> Option<CommitInfo>;
    pub fn frequency_snapshot(&self) -> FrequencySnapshot;
    pub fn restore_frequencies(&mut self, snapshot: FrequencySnapshot);
    pub fn adjust_frequency(&mut self, simplified: &str, delta: i32);
}
```

默认中文输入、中文标点、简体，开启学习和联想，候选上限 9，设置时限制到 1–9。匹配默认关闭纠错和模糊音。可设置 `match_options.correction = true` 和 `match_options.fuzzy_pairs = vec![("z".into(), "zh".into())]`。直接读 `preedit()` 获取修改设置、调整词频或恢复快照后的新列表。

`load_default()` 使用编译时嵌入的仓库 `data/lexicon.tsv`，运行时无需工作目录或网络。更新内置词库后需要重新编译。也可用 `from_tsv` 载入 UTF-8 内容，每行依次为拼音、简体、繁体、i32 权重，以 Tab 分隔，无表头。可直接用 `new` 注入小词库。调用 `new_session()` 共享只读索引，设置恢复默认，词频和组合均为空。

`load_default()` 和 `load_with_entries()` 在建索引前通过 zhhz 内置的 OpenCC 台湾正体规则（`s2tw`）统一内置词和账号词的繁体列。按整词转换可区分「後」与「皇后」，保留「發」「髮」等不同候选。简体列、原始权重和账号词频键保持不变。直接用 `new` 或 `from_tsv` 注入的词库沿用调用方提供的字形。

账号正式词库可用 `user_words.iter().map(Entry::from).collect()` 转为词条，再调用 `Engine::load_with_entries(extra)` 合并建索引。以简体词和归一化拼音为键，账号词条覆盖同键内置词条，采用账号设置的权重。正式词保存或调权后，宿主使用最新列表重建会话并恢复账号设置和词频快照。仅在词库完全相同的输入上下文之间使用 `new_session()`。将 `InputSettings` 的五个同名开关复制到 `Settings`，匹配选项取 `InputSettings::match_options()`，词频可直接用 `ProfileData::frequencies` 恢复。

## 按键与上屏

- 每次调用 `handle_key` 后用返回的 `preedit` 整体替换旧视图。仅将 `Some` 中的字符串上屏一次。`handled == false` 时把原键交还宿主，此时没有提交，候选仍可能需要关闭。英文模式下字母和数字直通。
- `punctuation_follows_language` 默认为 `true`。`ToggleLanguage` 切到英文时使用英文标点，切回中文时使用中文标点。设为 `false` 时保留当前标点。两种设置下均可用 `TogglePunctuation` 手动切换标点。
- 拼音输入保留原串，支持字母、ü 和音节分隔符。候选的 `entry.pinyin` 提供标准拼写，`entry.simplified` 为完整简体词频键。`text` 是当前字形的实际待上屏文本。数字 1–9 对应下标 0–8，点击用 `Select(下标)`。越界点击忽略。
- 预编辑不展示自动拼接的整句。默认候选中，精确匹配开头若干音节的词按字数从多到少排列，首音节单字排在这些词之后。选中前缀后继续匹配剩余拼音，例如在 `mengxingshifen` 中选「梦醒」后，可继续选「时分」。退格撤销上一次选词，全部选完才一次上屏。手动进入逐字模式时仍按单个音节选字。标点和符号只结算词库中的完整候选，缺少完整候选时提交原串。
- Windows 宿主向本地引擎和后台进程传入相同的词条。内置词库已收录的同字同音单字，导入权重和旧版未标记权重按 `内置最高分 + (floor(log2(权重)) + 1) // 2` 计算，1–100 对应加 0–3 分。新版设置中主动编辑的单字用 `manual_weight` 标记，直接使用指定权重。缺少内置读音的字和多字词沿用账号权重。以上处理均在叠加学习增量之前完成，不修改导入数值。
- 中文模式有完整英文命中时，全拼中文候选至少保留首位，其他全拼候选按含学习增量的权重与英文比较，同分中文在前。没有全拼命中时，覆盖全部输入且同时含完整与缩写音节的混拼首选，若得分不低于英文，也可排在英文前（如 went → 问题）。其余简拼、音节补全、模糊音和逐音节候选随后，中文纠错再后，英文纠错排在列表末尾。不完整拼音占满候选时，至少两项的列表为最匹配的英文纠错保留一个末位。
- 空格选择第一项，无匹配时提交原串。回车提交原串。退格删末字符，Esc 取消。切换英文前提交未完成的原串。直接用 `set_settings` 改变语言会取消组合。切换标点不改变输入语言，切换简繁立即刷新候选。
- 联想时 `raw` 为空，`entry` 为完整词，`text` 仅含续词。数字、点击或空格选择，Esc 或退格取消，新的拼音直接替换联想。联想按完整词的词库权重和学习增量排序。繁体候选按实际输出去重，联想沿用所选前缀的繁体字形。
- 中文标点转换常用 ASCII 标点，英文标点保留原字符。`InsertSymbol("℃".into())` 可由符号面板直接提交任意非空字符串。输入标点或符号时先结算当前拼音首选或原串，拼接为一次提交，不自动选取联想。
- 快照是简体词到有符号排序增量的映射，自动学习每次选中加 1。手动调整可为负，饱和相加，零值移除。关闭学习保留已有增量。恢复快照为整表替换。词条的原始权重与快照增量合计参与排序。

### 组词观察

- 宿主在成功上屏后调用 `take_commit_info()` 消费本键的元数据。每次按键先清空上次的元数据，重复读取同一次按键返回 `None`。两个字段都为空时也返回 `None`。
- 新词观察仅来自选中的多字拼音组词。引擎在内置和正式账号词库中按简体词、归一化拼音查重。逐字选完后，观察使用完整的简体词和拼音。提交原串、独立符号、联想续词或生僻字时不会产生新词观察。
- `learned_word` 是本键实际加 1 的简体键，涵盖拼音和联想候选。关闭自动学习时该字段为空，组词观察仍可产生。宿主可把 `new_word` 转为 `pinyin_profiles::Word`，连同 `learned_word` 交给 `ProfileStore::record_input`。使用该接口持久化学习时，同一次上屏只保存一次增量。
- 宿主按账号的收集开关将观察暂存在存储层。确认加入用户词库后，才把该词条随正式词库重载到引擎。

### 生僻字模式

- 组合串为空时发送 `ToggleRareCharacter` 进入，用 `rare_active()` 判断模式。已有普通组合串时保留当前视图，宿主可提示先选词或按 Esc 取消。再次触发或按 Esc 退出。部件索引随程序嵌入，在第一次尝试进入时载入并在进程内复用。载入失败时 `rare_active()` 仍为 `false`。
- 在模式内输入部件拼音，可连写，也可用空格或单引号分隔。`Space` 插入部件间空格，退格删除末字符，保留模式以继续编辑。`Preedit.raw` 提供原始查询。回车不提交查询串。切换输入语言会取消查询。
- `CandidateKind::RareCharacter` 候选的 `text` 是单字，`entry.pinyin` 是该字的索引读音，目前为无调拼音。数字 1–9 或 `Select(下标)` 只提交选中的字并退出，不创建学习、联想或新词观察。
- CLI 可运行 `cargo run -q -p pinyin-engine -- :rare "shui shui shui" 1`，选择「淼」。交互输入也可依次发送 `:rare`、`shui shui shui`、`1`，或用 `:esc` 退出。

## 宿主示例

```rust
use pinyin_engine::{Engine, KeyEvent};

fn main() -> std::io::Result<()> {
    let mut engine = Engine::load_default()?;
    for ch in "nihao".chars() {
        engine.handle_key(KeyEvent::Char(ch));
    }
    let result = engine.handle_key(KeyEvent::Space);
    assert_eq!(result.commit.as_deref(), Some("你好"));
    let snapshot = engine.frequency_snapshot();
    assert_eq!(snapshot["你好"], 1);
    Ok(())
}
```
