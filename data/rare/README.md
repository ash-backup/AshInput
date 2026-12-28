# 生僻字部件索引

`pinyin-components` 将 `components.tsv` 编入二进制。运行时可离线加载，检索只需输入部件的无调全拼。

## 上游快照和许可

| 本地原文件 | 固定版本和来源 | 许可 |
| --- | --- | --- |
| `source/cjk-decomp.txt` | Gavin Grover 编制的 CJK Decomposition Data，来自 amake fork 的 2018-06-09 [提交 `c29b391fd6267e7a3541387e03a3dd60b1cd34d1`](https://github.com/amake/cjk-decomp/tree/c29b391fd6267e7a3541387e03a3dd60b1cd34d1)。[原始文件](https://raw.githubusercontent.com/amake/cjk-decomp/c29b391fd6267e7a3541387e03a3dd60b1cd34d1/cjk-decomp.txt) | Apache-2.0，见 [LICENSE-Apache-2.0.txt](LICENSE-Apache-2.0.txt) |
| `source/Unihan.zip` | The Unicode Consortium，[Unicode 17.0.0 原始发布包](https://www.unicode.org/Public/17.0.0/ucd/Unihan.zip)。使用 `Unihan_Readings.txt` 的 [`kMandarin`](https://www.unicode.org/reports/tr38/#kMandarin) | Unicode License V3，见 [LICENSE-Unicode.txt](LICENSE-Unicode.txt) |

原文件保持上游字节内容。`components.tsv` 是派生数据，包含拆解、次数还原、读音关联和拼音归一化。原文件、许可文本和派生索引的 SHA-256 以及转换统计见 [manifest.json](manifest.json)。

## 离线重建与核对

在工作区根目录运行下列命令，使用 Python 3.9 或更新版本的标准库。

```powershell
python scripts/convert_rare.py
python scripts/convert_rare.py --check
```

脚本先核对原文件和许可文本的固定 SHA-256，再生成 UTF-8 和 LF 换行的 `components.tsv` 与 `manifest.json`。`--check` 比较两个产物的全部字节。索引每行依次存储以空格分隔的部件拼音、候选字和候选拼音，列间用 Tab 分隔。

## 转换与检索规则

- 按上游列出的顺序保留部件。`ra`、`rd` 等双重结构还原为两次，`r3*`、`r4*` 和 `r5*` 按数字还原。`r/a` 和 `rsq` 各一条，重复次数无法从快照文档确认，因此跳过这两条拆解关系。
- 保留直接拆解，并可逐个替换复合部件或五位数字中间部件。每个候选沿任一展开路径最多替换四次，每种序列最多八个部件。已访问的序列和重新包含候选字自身的序列跳过。缺少读音的部件可继续展开，只有所有部件都有读音的完整序列进入索引。
- 读音采用 `kMandarin`。部件可使用该字段中的任一读音，候选字展示第一读音。拼音转成小写，去掉声调，把 `ü` 写为 `v`。数字中间部件及缺少 `kMandarin` 的字可参与拆解。候选只收录有 `kMandarin` 且能形成可读序列的字符。
- 检索匹配完整序列，支持连续拼接，以及用空白、`'` 或 `’` 指定音节边界，可混合使用。接受大小写与 `ü`／`v`，归一化后最多 64 个拼音字母。相同候选字只返回一次。排序依次按最少展开次数、基本统一汉字区（U+4E00–U+9FFF）优先、Unicode 码位升序，最后按部件拼音序列排列。同一查询的 `limit` 取得稳定前缀。

快照共 85,238 条拆解关系、44,348 个带 `kMandarin` 的字。索引收录 38,664 个候选字、107,086 个连续拼音键和 140,898 条记录，其中 33,242 条为直接拆解，107,656 条经展开得到。拆解数据含 10,487 个数字中间部件，32,879 个单字符条目缺少候选读音，3,208 个有候选读音的条目在展开限制内无法形成可读序列。
