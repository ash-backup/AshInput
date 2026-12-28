# Ash输入法

Ash输入法 1.0 面向 Windows 10/11，包含拼音输入引擎、命令行宿主、原生 TSF 文本服务和本地设置中心。

## Windows 试用

在 [GitHub Releases](https://github.com/ash-backup/AshInput/releases/latest) 获取 Windows 安装包，或按[Windows 出包与验收流程](docs/windows-release.md)从源码构建。安装后，在简体中文语言选项中添加「Ash输入法」，按 `Win + 空格` 切换。

1. 试用 Debug 候选时，以日常 Windows 用户运行候选目录中的 `pinyin-settings.exe`。从源码使用 x64 目标构建时，默认路径为 `.\target\x86_64-pc-windows-msvc\debug\pinyin-settings.exe`。设置中心依赖 Microsoft Edge WebView2 Evergreen Runtime，可在注册 TSF 前单独运行。首次打开将进入四步向导。
2. 要在记事本等应用中输入，按手册将 Debug DLL 和 `pinyin-settings.exe` 放在固定目录，每个 DLL 旁各放一份设置程序。以管理员身份注册 x64 DLL，有 32 位宿主联调需求时同时注册 x86 DLL。随后回到日常用户，在简体中文语言选项中添加「Ash输入法」，按 `Win + 空格` 切入，输入 `nihao` 后按空格选词。[安装、复查与卸载](docs/tsf.md#安装复查与卸载)
3. 联调完成后切出本输入法、关闭相关宿主，再对已注册的位数分别执行卸载和复查。[QA 桌面联调](docs/tsf.md#qa-桌面联调)列有原生候选窗、设置与词库的复现步骤。

## 目录与接口

- [pinyin-engine](crates/pinyin-engine/) 管理按键、预编辑、选词、联想、学习和会话快照。[引擎 API](docs/engine-api.md) 列出平台与 UI 可调用的 Rust 接口、按键消费规则和账号切换注意事项。
- [pinyin-matcher](crates/pinyin-matcher/) 负责拼音检索、模糊音、纠错和前缀联想。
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

## 许可证

项目源码采用 [GNU GPL 3.0（GPL-3.0-only）](LICENSE)。内置数据按各自的许可分发，来源、署名和许可分别见[中文词库](data/README.md)、[英文词库](data/english/README.md)和[生僻字索引](data/rare/README.md)。
