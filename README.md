# Ash输入法

Ash输入法 1.0 面向 Windows 10/11，包含拼音输入引擎、命令行宿主、原生 TSF 文本服务和本地设置中心。

## Windows 试用

在 [GitHub Releases](https://github.com/ash-backup/AshInput/releases/latest) 获取 Windows 安装包，或按[Windows 出包与验收流程](docs/windows-release.md)从源码构建。安装后，在简体中文语言选项中添加「Ash输入法」，按 `Win + 空格` 切换。

1. 试用 Debug 候选时，以日常 Windows 用户运行候选目录中的 `pinyin-settings.exe`。从源码使用 x64 目标构建时，默认路径为 `.\target\x86_64-pc-windows-msvc\debug\pinyin-settings.exe`。设置中心依赖 Microsoft Edge WebView2 Evergreen Runtime，可在注册 TSF 前单独运行。首次打开将进入四步向导。
2. 要在记事本等应用中输入，按手册将 Debug DLL 和 `pinyin-settings.exe` 放在固定目录，每个 DLL 旁各放一份设置程序。以管理员身份注册 x64 DLL，有 32 位宿主联调需求时同时注册 x86 DLL。随后回到日常用户，在简体中文语言选项中添加「Ash输入法」，按 `Win + 空格` 切入，输入 `nihao` 后按空格选词。[安装、复查与卸载](docs/tsf.md#安装复查与卸载)
3. 联调完成后切出本输入法、关闭相关宿主，再对已注册的位数分别执行卸载和复查。[QA 桌面联调](docs/tsf.md#qa-桌面联调)列有原生候选窗、设置与词库的复现步骤。

## 手写匹配

遇到“彧”“夔”等难拼的字，把光标放在输入框中，点击状态浮窗的 **写**，在左侧米字格里按住鼠标左键书写。每松开一次左键，右侧就会刷新候选。点击候选或按数字键 1–9 上屏，选字后面板自动关闭。

- 按退格键或点击“撤销”回退一笔，点击“清空”重写。按 Esc 关闭面板。
- 在“设置中心 → 快捷键 → 手写匹配”中可为当前账号录制快捷键，默认未绑定。
- 识别在本机完成，笔迹不写入用户词库。内置模板覆盖 9,507 个字符，建议按常用笔顺逐笔写，连笔或笔顺差异可能影响排序。

## 目录与接口

- [pinyin-engine](crates/pinyin-engine/) 管理按键、预编辑、选词、联想、学习和会话快照。[引擎 API](docs/engine-api.md) 列出平台与 UI 可调用的 Rust 接口、按键消费规则和账号切换注意事项。
- [pinyin-matcher](crates/pinyin-matcher/) 负责拼音检索、模糊音、纠错和前缀联想。
- [pinyin-handwriting](crates/pinyin-handwriting/) 提取鼠标笔迹的转折、方向、长度和位置，与内置笔画模板匹配并按相似度排序。
- [pinyin-profiles](crates/pinyin-profiles/) 提供本地账号与配置存储。CLI 仅使用内存会话，退出后不保存学习记录。
- [pinyin-tsf](crates/pinyin-tsf/) 提供 Windows 原生输入法 DLL。安装、卸载、调试及免注册冒烟命令见 [TSF 使用说明](docs/tsf.md)。
- [pinyin-settings](crates/pinyin-settings/) 提供设置中心、首次向导、皮肤、词库管理和本地账号配置迁移。
- 内置中文词库使用 CC-CEDICT、SUBTLEX-CH 和 Rime 简拼。分发含内置词库的程序时请保留来源、署名及许可全文。[中文词库说明](data/README.md)
- 内置英文词库使用 FrequencyWords 2018。中文模式中，完整合法拼音保持中文优先，其余输入可匹配英文词或获得近似拼写建议。Windows 在单词边界输入大写字母可直接输入英文，空格或标点后可继续输入拼音。[英文词库及分发说明](data/english/README.md)

## 命令行试用

使用 Rust 1.89 或更新版本，在仓库根目录运行。首次构建需要可用的 Cargo 和工作区依赖。编译后的引擎从内嵌的 `data/lexicon.tsv` 和 `data/english/words.tsv` 查询中英文候选，可离线使用。

```powershell
cargo run -q -p pinyin-engine -- nihao :space :script zhongguo 1 1
cargo run -q -p pinyin-engine -- :lang Hello "," :punct Hello "," ":symbol=℃"
cargo run -q -p pinyin-engine
```

第一条示例依次上屏“你好”“中國”“人”，最后一项是联想续词。第二条输出合并为“Hello，Hello,℃”。无参数进入交互模式，每行一段输入或一个命令。键入 `nihao` 后另起一行输入 `:space` 或 `1` 选词。候选旁方括号显示完整词条的拼音。

| 输入 | 用途 |
| --- | --- |
| 普通文本、数字 1–9 | 逐字符输入，有候选时数字选词 |
| `:space`、`:enter` | 选首项、提交原串 |
| `:back`、`:esc` | 退格、取消组合或联想 |
| `:lang`、`:punct`、`:script` | 分别切换中英文输入、标点和简繁 |
| `:correct`、`:symbol=★`、`:quit` | 切换纠错、插入指定符号、退出 |

## 第三方库与数据来源

### 手写识别

手写匹配的原生 Rust 实现改编自 [gugray/hanzi_lookup](https://github.com/gugray/hanzi_lookup/tree/01f90c3ab99a8fadf0696c28e5eb097223c500db)，沿用 [GNU LGPL 3.0](data/handwriting/LICENSE-LGPL.txt)。该库由 [HanziLookupJS](https://github.com/gugray/HanziLookupJS) 移植而来，算法源自 Jordan Kiang 的 HanziLookup。Ash输入法直接在本地处理笔迹，增加了鼠标抖动过滤和单点笔画识别，无需加载 WebAssembly。

内置的 `mmah.bin` 取自 hanzi_lookup，包含 9,507 个字符的笔画模板。模板由 Shaunak Kishore 的 [Make Me a Hanzi](https://github.com/skishore/makemeahanzi) 笔画数据经 HanziLookupJS 转换而来，源字体为文鼎的 Arphic PL KaitiM GB 和 Arphic PL UKai，按 [Arphic Public License](data/handwriting/LICENSE-APL.txt) 分发。[数据来源、校验值与改编说明](data/handwriting/README.md)

### 其他主要 Rust 依赖

| 第三方库 | 用途 |
| --- | --- |
| [windows、windows-core](https://github.com/microsoft/windows-rs) | 调用 Windows 和 COM 接口，实现 TSF 文本服务与原生候选窗 |
| [Tao](https://github.com/tauri-apps/tao)、[Wry](https://github.com/tauri-apps/wry) | 管理设置中心窗口，通过 WebView2 显示设置界面 |
| [zhhz](https://crates.io/crates/zhhz) | 将词条转换为繁体中文 |
| [unicode-segmentation](https://crates.io/crates/unicode-segmentation)、[encoding_rs](https://crates.io/crates/encoding_rs) | 按字素划分候选窗文本，解码导入的词库文件 |
| [Serde](https://serde.rs/)、[serde_json](https://crates.io/crates/serde_json)、[uuid](https://crates.io/crates/uuid) | 读写配置与会话数据，生成账号标识 |

具体依赖版本见 [Cargo.lock](Cargo.lock)。Windows 完整安装包在版本目录的 `licenses/` 下提供 Rust 依赖清单与许可文件，手写识别和模板的许可位于 `data/handwriting/`。

## 许可证

项目主体采用 [GNU GPL 3.0（GPL-3.0-only）](LICENSE)。手写识别模块及笔画模板的来源、修改说明与许可见[手写匹配](data/handwriting/README.md)。内置数据按各自的许可分发，来源、署名和许可分别见[中文词库](data/README.md)、[英文词库](data/english/README.md)和[生僻字索引](data/rare/README.md)。
