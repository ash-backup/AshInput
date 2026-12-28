# Windows 出包与验收

每次功能修改完成后，从待交付源码运行出包入口。交接时附安装包路径、版本、SHA-256、共享候选目录及测试回执。视觉走查与宿主回归共用出包时的候选。

## 生成安装包

构建环境使用 64 位 Windows PowerShell 5.1、Rust 1.89.0、两个 Windows MSVC Rust 目标、MSVC C++ 构建工具和 Windows SDK。打包使用 Inno Setup 6.4.3 的 ISCC，默认从 PATH 查找。可用绝对路径指定编译器。 [Inno Setup 编译器](https://jrsoftware.org/inno-setup/documentation/topic_compilercmdline.htm)

~~~powershell
powershell.exe -NoProfile -File scripts/release/Build-Windows.ps1 -Iscc 'C:\Tools\Inno Setup 6\ISCC.exe'
~~~

省略版本时读取根目录 `Cargo.toml` 的工作区版本。正式发布时递增版本号。脚本按工作区清单、锁文件、源码、词库、必要许可和项目 Cargo 配置生成 SHA-256 清单。匹配的双架构候选通过配置、PE 和文件哈希检查后直接复用。缺少候选时，构建 TSF、设置中心和引擎后台，并在源码二次校验后冻结产物。

候选在 `tmp/shared-release-candidates/<源码指纹前 12 位>/`。完整安装包、引擎更新包与各自的 `.sha256` 文件在 `dist/windows/<版本>/<源码指纹前 12 位>/`。已有候选时可以用 `-NoBuild` 保证纯重包，缺少候选会立即退出。`-Offline` 适用于已缓存依赖的构建机，`-CargoTargetDirectory` 可为构建指定隔离缓存。只修改 `crates/pinyin-tsf/src/` 时，可通过 `-ReuseSettingsFrom` 指定已有共享候选复用两套设置程序。

出包后可用下列命令核对版本、校验文件、包内载荷和双架构 TSF 注册规则。`$innounp` 指向支持该 Inno 版本的 Innounp，`$setup` 和 `$candidate` 取出包入口的 `Installer` 和 `Candidate`。

~~~powershell
& scripts/release/Test-WindowsPayload.ps1 -Setup $setup -Candidate $candidate -Innounp $innounp
& scripts/release/Test-WindowsPayload.ps1 -Setup $engineUpdate -Candidate $candidate -Innounp $innounp
~~~

## 安装和升级

安装包以管理员身份把文件部署到 %ProgramFiles%\PinyinInput\Release。x64 Windows 注册同位数的 x64 与 x86 TSF，x86 Windows 注册 x86 TSF。安装目录包含相邻的设置程序、中文及英文词库、生僻字索引、数据署名和依赖许可。设置中心需要 Microsoft Edge WebView2 Evergreen Runtime。 [WebView2 Runtime 部署](https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution) [TSF 注册机制](https://learn.microsoft.com/en-us/windows/win32/tsf/text-service-registration)

安装后在 Windows 简体中文语言选项选择「Ash输入法」，随后可用 Win + 空格切换。开始菜单里的「Ash输入法设置」打开设置中心。由 Windows 的已安装应用入口卸载。升级和卸载均保留 %LOCALAPPDATA%\PinyinInput\profiles 中的账号、词频和用户词库。

### 完整包升级与修复

从 0.1.7 起，直接运行新版完整包，无需先卸载、关闭应用或重启 Windows。安装包将 DLL、设置程序和随附资料写入 `Release\<版本>\`，校验二进制文件后直接切换双架构 COM 路径并注册 TSF。升级期间保留中文语言配置和旧版文件。引擎仍使用 `Release\x64` 和 `Release\x86` 下按版本命名的文件。已加载旧 DLL 的应用可能继续显示旧面板，重新打开该应用即可加载新版。历史版本的文件由卸载程序统一清理，仍被占用的文件可能保留。

若旧安装包在卸载后提示重启或 Windows 显示「不可用输入法」，可以直接运行 0.1.7 或更高版本的完整包恢复注册。同版本修复会复用哈希匹配的已安装二进制文件。发布不同二进制文件时必须递增版本。引擎更新包无法恢复 TSF 注册。

### 引擎热更新

先安装支持热更新的完整安装包（从 0.1.5 起）。后续只更新引擎或内置词库时，运行版本号更高的 `AshInput-<版本>-Engine-Update.exe`。更新包以管理员身份安装，写入双架构的版本化引擎文件，并在文件到位后启用新版本。更新包只适用于兼容同一 TSF 通信协议及账号数据格式的引擎版本。TSF DLL、设置程序或许可清单有更新时使用完整安装包。

输入会话按需启动同位数的独立引擎进程，通过仅该子进程继承的管道传递输入。正在编辑的拼音继续使用原进程，下一段输入可以切换到新版。用户词频仍由 TSF 在成功上屏后写入。封闭或限制启动子进程的宿主可以使用 DLL 内置引擎。后台在组词期间意外退出时，该段预编辑会清除，后续输入会恢复。卸载会尝试清理各版本引擎文件，仍被占用的文件可能需要关闭对应应用后手动清理。

安装包会将 %ProgramFiles%\PinyinInput\Debug 下已注册的 x86 和 x64 DLL 路径切换至新版，供手动调试的文件仍留在 Debug 目录。其他路径的注册需要先从原路径卸载。自动验收在干净的 Windows 测试环境以管理员 PowerShell 执行。旧包应为较低版本的完整包。ProfileFixture 指向测试账号的 profiles 目录，包含通过设置导入词库后保存的快照。

~~~powershell
powershell.exe -NoProfile -File scripts/release/Test-WindowsLifecycle.ps1 -OlderSetup $olderSetup -Setup $setup -ProfileFixture $profiles -LogDirectory $qaLogs
~~~

脚本在锁定 DLL 和设置程序的情况下检查直接升级和同版本修复，验证 Debug 注册迁移、两个版本的文件和注册视图、升级前后账号快照，以及卸载后的注册清理和资料保留。遇到已有 Release、Debug 或账号目录时会在写入前退出。完整回执与安装日志落在 LogDirectory。
