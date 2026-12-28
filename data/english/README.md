# 英文词库

`words.tsv` 是供 `pinyin-engine` 随包加载的静态词库。每行依次为一个唯一的 `[a-z]+` 单词和整数词频权重，两列以 Tab 分隔。文件使用 ASCII 和 LF，无 BOM、表头或注释。英文纠错沿用行号顺序，完整拼写的英文候选使用权重与中文候选合排。

## 来源和署名

此词库改编自 **Hermit Dave（hermitdave / Invoke IT Limited）的 FrequencyWords 2018 英文 50,000 项词频表**。版本固定为上游提交 `525f9b560de45753a5ea01069454e72e9aa541c6` 的 `content/2018/en/en_50k.txt`。[上游正式发布说明](https://invokeit.wordpress.com/2019/02/15/word-list-by-frequency-based-on-open-subtitle-corpus-2018/) · [固定版本的源数据](https://github.com/hermitdave/FrequencyWords/blob/525f9b560de45753a5ea01069454e72e9aa541c6/content/2018/en/en_50k.txt)

FrequencyWords 使用 OPUS OpenSubtitles 2018 的字幕语料制表。感谢 OpenSubtitles.org 及 OPUS 的语料整理者 Pierre Lison、Jörg Tiedemann 和 Milen Kouylekov。[OpenSubtitles.org](https://www.opensubtitles.org/) · [OPUS 数据集](https://opus.nlpl.eu/datasets/OpenSubtitles/v2018) · [LREC 2018 论文](https://www.lrec-conf.org/proceedings/lrec2018/summaries/294.html)

固定提交的上游 README 明确将数据内容按 **Creative Commons Attribution-ShareAlike 4.0 International（CC BY-SA 4.0）** 发布，并将同仓库的代码按 MIT 发布。`words.tsv` 及本目录的上游快照均按 CC BY-SA 4.0 分发。按许可证第 3 条，分发时保留来源、署名、修改说明及许可证。请将 `words.tsv`、本 README 和 `LICENSE-CC-BY-SA-4.0.txt` 随安装包交付，以便用户离线查阅。引擎集成时直接加载随包的 `words.tsv`，运行时无需网络、Python 或源快照。[上游许可证声明](https://github.com/hermitdave/FrequencyWords/blob/525f9b560de45753a5ea01069454e72e9aa541c6/README.md#license) · [CC BY-SA 4.0 正文](https://creativecommons.org/licenses/by-sa/4.0/legalcode.en)

## 修改和离线复现

仅保留上游词条中已经符合 `[a-z]+` 的词。单字母只保留 `a` 和 `i`，双字母通过脚本内的独立单词清单筛选，去除 `d`、`br` 等字幕切分残片和缩写。若同一词重复，取其最大出现次数。按出现次数降序排序，次数相同时按 ASCII 字典序排序。

权重使用和中文词库相同的对数函数。英文出现次数先除以原词频表的总出现次数，再乘以 500,000 并取整。这个参考量用于校准中文模式下的混排，令英文高频词能与中文常用词竞争，同时保留英文词库内部的频次顺序。

`frequencywords-2018-en-50k.txt.gz` 是上游文件的无损 gzip 快照。解压后的 SHA-256 为 `5351ff405b1126ef555791dd4d9798a48e3e9a501a9fc481a9da957752cfb458`。校验脚本会先核对源指纹，再按规则重新生成并逐字节比较 `words.tsv`。在项目根目录用 Python 3 标准库执行以下命令。

```powershell
python -B scripts/convert_english.py
```

需要重建时执行 `python -B scripts/convert_english.py --write`。两条命令均可离线运行。

| 项目 | 校验值 |
| --- | --- |
| 上游词频记录 | 50,000 |
| 输出词条 | 46,337 |
| `next` 行号 | 238 |
| `words.tsv` 大小 | 510,607 字节 |
| `words.tsv` SHA-256 | `176fd51858be18ee1b11969681c7eabe774ea974dd3d55768bcfd82497ef1e96` |
