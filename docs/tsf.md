# Windows TSF 安装、运行与联调

从工作区根目录打开 64 位 Windows PowerShell 5.1。以下双位数流程面向 Windows 10/11 x64。Windows 10 x86 只能使用 x86 DLL、x86 设置程序及本机 System32 下的 PowerShell。

## 准备 Debug 候选

联调使用 QA 同轮交付的 DLL 和 EXE。若需要从源码生成 Debug 候选，使用 Rust 1.89 或更新版本、MSVC C++ 构建工具和 Windows SDK。构建 x86 DLL 时还要安装 i686 Rust 目标并具备 MSVC x86 链接环境。

```powershell
cargo build --locked -p pinyin-tsf -p pinyin-settings --target x86_64-pc-windows-msvc --message-format=short
cargo build --locked -p pinyin-tsf -p pinyin-settings --target i686-pc-windows-msvc --message-format=short
```

| 文件 | 上述命令的默认输出 | 本文用于注册的固定路径 |
| --- | --- | --- |
| x64 TSF DLL | `target\x86_64-pc-windows-msvc\debug\pinyin_tsf.dll` | `%ProgramFiles%\PinyinInput\Debug\x64\pinyin_tsf.dll` |
| x86 TSF DLL | `target\i686-pc-windows-msvc\debug\pinyin_tsf.dll` | `%ProgramFiles%\PinyinInput\Debug\x86\pinyin_tsf.dll` |
| x64 设置 EXE | `target\x86_64-pc-windows-msvc\debug\pinyin-settings.exe` | `%ProgramFiles%\PinyinInput\Debug\x64\pinyin-settings.exe` 和 `%ProgramFiles%\PinyinInput\Debug\x86\pinyin-settings.exe` |
| x86 设置 EXE | `target\i686-pc-windows-msvc\debug\pinyin-settings.exe` | Windows 10 x86 使用 `%ProgramFiles%\PinyinInput\Debug\x86\pinyin-settings.exe` |

以上命令使用默认 Cargo 输出目录。使用 `CARGO_TARGET_DIR` 时按实际产物位置调整源路径。若省略 `--target` 且 Cargo 使用原生 x64 默认目标，产物在 `target\debug`。设置中心历史候选使用该目录。

TSF 从已加载 DLL 的同目录启动 pinyin-settings.exe。文件名固定，启动时使用该绝对路径。x64 Windows 的两个目录可以放同一份 x64 设置 EXE，x86 DLL 会将它作为独立进程启动。32 位宿主仍须加载 x86 DLL。[设置启动实现](../crates/pinyin-tsf/src/shell/launch.rs)

设置中心依赖 Microsoft Edge WebView2 Evergreen Runtime。缺少时使用微软提供的在线引导程序或离线安装包。安装程序以普通权限运行时按用户部署，以管理员身份运行时可按机器部署。设置程序自身按普通用户运行。[Microsoft WebView2 部署说明](https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution)

## Debug 与免注册冒烟

在 x64 PowerShell 中准备两个宿主。System32 是 x64，SysWOW64 是 x86。每次调用后检查 `$LASTEXITCODE`，非零时先处理报错。

```powershell
$tsfScript = (Resolve-Path -LiteralPath 'scripts\tsf\tsf.ps1').Path
$ps64 = Join-Path $env:windir 'System32\WindowsPowerShell\v1.0\powershell.exe'
$ps86 = Join-Path $env:windir 'SysWOW64\WindowsPowerShell\v1.0\powershell.exe'

function Invoke-TsfScript {
    param($ProbeHost)
    & $ProbeHost -NoProfile -STA -File $tsfScript @args
}
```

```powershell
Invoke-TsfScript $ps64 -Action Smoke -Dll 'target\x86_64-pc-windows-msvc\debug\pinyin_tsf.dll'
Invoke-TsfScript $ps86 -Action Smoke -Dll 'target\i686-pc-windows-msvc\debug\pinyin_tsf.dll'
```

检查其他构建产物时，将 `-Dll` 改为对应 DLL 的路径。需要调试注册过程时，可加 `-PauseForDebugger`，按提示附加宿主 PID 并使用同次构建的 PDB。

- Smoke 在普通权限下直接加载同位数 DLL。检查四个标准导出、错误 CLSID 和 IID、拒绝聚合、工厂创建和扩展接口、IUnknown 身份、服务器锁与对象释放后的卸载状态。预期 PASS exports=4 ... unload=0/1/0，退出 0。
- 系统安装、Win + 空格、原生候选窗、WebView2 设置窗和跨进程联动可按下文的桌面联调步骤检查。

## 安装、复查与卸载

### 放置和注册

将 `%ProgramFiles%\PinyinInput\Debug` 作为本文的固定测试目录。使用管理员 PowerShell 创建目录、复制文件和执行 `Install`。先切到其他输入法并关闭加载旧 DLL 的宿主。若同架构已有注册且指向其他路径，先用原路径执行卸载。仅联调 x64 时省略 x86 目录、复制、注册及后续 x86 复查。

```powershell
$root = Join-Path $env:ProgramFiles 'PinyinInput\Debug'
$dir64 = Join-Path $root 'x64'
$dir86 = Join-Path $root 'x86'
$dll64 = Join-Path $dir64 'pinyin_tsf.dll'
$dll86 = Join-Path $dir86 'pinyin_tsf.dll'
$settingsSource = 'target\x86_64-pc-windows-msvc\debug\pinyin-settings.exe'
New-Item -ItemType Directory -Force -Path $dir64, $dir86 | Out-Null
Copy-Item -LiteralPath 'target\x86_64-pc-windows-msvc\debug\pinyin_tsf.dll' -Destination $dll64 -ErrorAction Stop
Copy-Item -LiteralPath 'target\i686-pc-windows-msvc\debug\pinyin_tsf.dll' -Destination $dll86 -ErrorAction Stop
Copy-Item -LiteralPath $settingsSource -Destination $dir64 -ErrorAction Stop
Copy-Item -LiteralPath $settingsSource -Destination $dir86 -ErrorAction Stop

Invoke-TsfScript $ps64 -Action Install -Dll $dll64
Invoke-TsfScript $ps86 -Action Install -Dll $dll86
```

保持 DLL 和 EXE 在注册时的位置直到卸载完成。安装会自动复查当前位数 COM 视图和共享 TSF 项。也可从普通 PowerShell 重新初始化上面的宿主和路径变量，运行只读复查。

```powershell
Invoke-TsfScript $ps64 -Action Verify -Dll $dll64
Invoke-TsfScript $ps86 -Action Verify -Dll $dll86
```

两条均预期 PASS installed=True sharedTsf=True。脚本检查 HKLM 下当前架构的 SOFTWARE\Classes\CLSID\<CLSID>\InprocServer32 默认值等于 DLL 完整路径，ThreadingModel=Apartment，并检查共享的 SOFTWARE\Microsoft\CTF\TIP\<CLSID> 下 LanguageProfile\0x00000804\<profile>、Category\Category\<keyboard>\<CLSID> 和 Category\Item\<CLSID>\<keyboard>。

| 标识 | 值 |
| --- | --- |
| COM CLSID | {F5DFA1B0-B81B-4262-A889-376B19C90620} |
| 简体中文 profile | {2ECC7D02-69C3-4137-BD1C-86CC66BC2317} |
| 键盘类别 | {34745C63-B2F0-4784-8B67-5E12C8701A31} |

失败时记录 FAIL 行的 stage 和 HRESULT。PE architecture 表示宿主与 DLL 位数不符；administrator permission 表示未提升；registry verification 表示实际注册与预期不符。脚本原生错误若带 rollback，则 0x00000000 表示逆序恢复成功，其他值需复查剩余注册项。[TSF 注册实现](../crates/pinyin-tsf/src/registration.rs)

### 首次向导和语言切换

1. 回到日常 Windows 用户，运行 & (Join-Path $dir64 'pinyin-settings.exe')，其中 $dir64 为上表 x64 目录。首次启动依次完成「欢迎」「输入习惯」「外观」「确认设置」。测试可启用临时词收集并选择浅色、青竹。完成后关闭并重开，确认进入设置中心且选项保留。「暂不设置」接受默认设置并延后启用临时词收集。设置页可从「设置向导」重走。
2. 用同一 Windows 用户添加「中文（简体，中国）」及其「Ash输入法」键盘。Windows 11 在「设置 → 时间和语言 → 语言和区域 → 中文（简体，中国）→ 语言选项 → 键盘」。Windows 10 在「设置 → 时间和语言 → 语言 → 首选语言 → 中文（简体，中国）→ 选项 → 键盘」。若未列出，选择「添加键盘」。语言组件受系统策略管理时按测试机提示处理。[Microsoft Windows 语言与键盘选项](https://support.microsoft.com/en-gb/windows/hardware/input-devices/manage-the-language-and-keyboard-input-layout-settings-in-windows)
3. 在普通权限的记事本中按 Win + 空格 或使用任务栏输入语言列表选择「Ash输入法」。如已注册而列表未刷新，关闭重开语言设置和宿主，必要时注销再登录。输入法内部默认单按 Shift 切换中英文、Ctrl + . 切换中英文标点、Ctrl + Shift + F 切换简繁，实际键位以当前账号「快捷键」页为准。
4. 设置、账号和词库保存在同一 Windows 用户的 `%LOCALAPPDATA%\PinyinInput\profiles`。首次向导复验可用干净的测试 Windows 用户；只验证设置程序时，也可让单独的测试进程使用空的测试 LOCALAPPDATA，并在该目录下重启验证持久化。要验证 TSF 联动，应让设置和宿主共用用户存储。

### 卸载

1. 在测试用户的简体中文语言选项中移除「Ash输入法」键盘，或至少先切到其他输入法。保存工作并关闭设置中心及加载 DLL 的宿主。若文件仍被占用，注销后重试。
2. 保留原 DLL，用管理员权限卸载。双位数安装时先卸载 x86 并复查其 COM 视图，确认 x64 仍然有效，再卸载 x64。只装了 x64 时，从 x64 卸载开始。

```powershell
Invoke-TsfScript $ps86 -Action Uninstall -Dll $dll86
Invoke-TsfScript $ps86 -Action VerifyRemoved -Dll $dll86
Invoke-TsfScript $ps64 -Action Verify -Dll $dll64
Invoke-TsfScript $ps64 -Action Uninstall -Dll $dll64
Invoke-TsfScript $ps64 -Action VerifyRemoved -Dll $dll64
```

先卸载的位数应报告 installed=False sharedTsf=True，另一位数 Verify 应通过。最后一个版本卸载后应报告 installed=False sharedTsf=False；双位数卸载可对两边都再跑一次 VerifyRemoved。验证幂等性时，分别对同一 DLL 路径连续执行两次 Install 和两次 Uninstall。复查完成后，由管理员删除本次放置的 DLL 和 EXE。TSF 卸载保留用户资料和 WebView2 Runtime；若要移除测试资料，先按需导出，再处理该测试用户的 `%LOCALAPPDATA%\PinyinInput`。

## QA 桌面联调

使用同轮共享候选和普通权限的设置中心及文本宿主。在「账号与配置」用「新建账号」准备两个测试账号 A（例如「联调甲」）和 B（「联调乙」）。Windows 10/11 各做一轮，在任务管理器确认至少一个宿主为 x64、一个为 x86。记录 Windows 版本、宿主位数、DLL 和 EXE 的 SHA-256，以及注册、窗口和上屏结果。

| 验收项 | 操作 | 通过条件 |
| --- | --- | --- |
| 原生候选窗 | 在空白文本框切入本输入法，中文简体下键入 nihao。先用数字选「你好」，再重输并用鼠标点选。重新输入后按 Esc，再用两个编辑窗口测试切换焦点。若测试机配有不同缩放的显示器，将窗口跨屏并重复。 | 候选窗跟随光标、鼠标点选保留编辑焦点、目标文本仅上屏一次。Esc 或失焦后旧候选消失。跨屏后候选窗仍贴近当前光标。 |
| 翻页与联想 | 将候选数设为每页 3 项，输入 ni 并按 PageDown。在次页按 1；重输 ni 后用箭头翻到同页并点第一项。开启联想，选中「中国」后试选一个后续词；重试后用 Esc 关闭联想。 | 两种选法均提交次页第一项。联想只追加所选的后续文字，Esc 结束联想且不追加文字。 |
| 淼的读音及上屏 | 默认按 Ctrl + Alt + R，键入 shui、空格、shui、空格、shui。在原生窗中核对「淼」和读音 miao；分别用该项数字键和鼠标完成两次选择。 | 显示字及读音。每次只上屏「淼」，预编辑及查字候选关闭。 |
| 设置入口 | 分别从 x64、x86 宿主的输入法菜单选「设置中心」「临时词库」「当前账号」。可用 EXE 无参数、--page=pending 或 --account-picker 分别独立核对三个入口。完成首次向导后，再按默认 Ctrl + Alt + Q 调出账号选择器。 | 各入口打开对应页面或独立选择器，普通用户可以保存。关闭、重开后可读回。 |
| 主题 | A 在「外观与候选窗」选浅色和青竹，打开宿主取一次候选。回设置改为深色、湖蓝，再打开候选窗，重开设置验证保存。若在候选窗仍可见时由独立进程保存外观，观察刷新前后的组合和高亮。 | 设置预览、原生候选窗和短提示使用所选主题，重开可读回。可见候选刷新时保留组合与高亮。语言栏和候选窗共用 Windows 系统菜单，由系统绘制。 |
| 临时词转正 | A 打开「临时词库 → 自动收集临时词」。宿主输入 nihaozhongguo，选择整条「你好中国」。Esc 关闭余留联想，打开设置的临时词库。对该词点「确认加入」，先取消一次，再重开提交，词频填 80。 | 首次上屏后临时库显示「你好中国」及 ni hao zhong guo，用户词库搜索无该条；取消后临时词保留。保存后临时条目移除，用户词库能按词或拼音搜到词频 80，下一次组合能选择该词。 |
| Google 导入 | A 在用户词库「添加词条」预置「霓昊 / ni hao」，词频 37。将下方样本保存为 UTF-8 qa-google.txt。从 B 的「词库与词频」打开「导入 Google 拼音词库…」，指定 A，选文件并预览，先取消再重复并确认。确认后先在 B 输入 nihao，再切到 A 开始新组合并输入 nihao。 | 预览为新增 1、重复 1、异常 1，异常指向第 3 行。取消无写入。确认只向 A 加入「妮灏」，原「霓昊」词频仍为 37。B 的账号和候选未受影响，A 的下一次组合使用已导入词库。 |
| 手写匹配 | 在记事本点击状态浮窗的“写”，画横、竖，撤销一笔，再清空。逐笔写“彧”或“夔”，翻页后点击候选。给手写匹配录制 Ctrl + Alt + H，再用快捷键打开空面板并按 Esc。 | 焦点保留在记事本，落笔时正文不变。每次抬笔更新候选，撤销恢复上一笔的结果，清空移除候选。选字只上屏一次，关闭后不保留笔迹。 |
| 账号隔离及迁移 | 在 A 保留已导入词条、主题和自定义生僻字快捷键（如 Alt + Shift + 7），在 B 保持不同主题与默认快捷键。分别切换并开始新组合，输入 nihao 并核对用户词、词频和快捷键。A 上屏已有用户词后查 B 的顺序和词库。将 A 的输入设置与外观、快捷键、用户词库导出，再以新名称导入配置。 | 切回 A 可恢复其输入设置、主题、快捷键和词库，B 未收到 A 的临时词、用户词或学习数据。导入创建独立账号，所选内容与导出一致，临时词未进入导出包。 |

```text
霓昊 99 ni hao
妮灏 80 ni hao
坏数据
```

若要复查两个账号间的组合归属，在 A 开始组合，再从独立设置窗口切换账号后回到原宿主完成输入。同时记录宿主是否因失焦取消组合。
