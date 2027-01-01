# 基础拼音词库

随产品分发 `lexicon.tsv` 或嵌入该数据的程序时，请一并保留本说明、[CC BY-SA 4.0 许可全文](CC-BY-SA-4.0.txt)及 [Apache 2.0 许可全文](Apache-2.0.txt)。本项目按 CC BY-SA 4.0 发布合成词库的改编，保留各上游数据的原有署名与许可。

## 来源和署名

### CC-CEDICT

CC-CEDICT 由社区贡献者维护，MDBG 发布，许可为 CC BY-SA 4.0。参考作品 CEDICT，Copyright (C) 1997, 1998 Paul Andrew Denisowski。本项目保留通过过滤的简繁字形和读音，移除释义、合并重复并重算权重。[CC-CEDICT 下载与许可](https://www.mdbg.net/chinese/dictionary?page=cc-cedict)

`cedict.zip` 的快照内文件为 `cedict_ts.u8`，标注版本 1.0，格式 ts，UTF-8，时间 2026-12-14T02:06:03Z。SHA-256 为 `cf0868732d9ef0812d2b40daf0a5422518e8091055cbcc8bb82b08d3096122b4`。

### SUBTLEX-CH

Qing Cai、Marc Brysbaert（2010），*SUBTLEX-CH: Chinese Word and Character Frequencies Based on Film Subtitles*，PLOS ONE 5(6), e10729。本项目使用论文附件的词频和字频计数，语料约有 3,355 万词和 4,684 万字。作者 Marc Brysbaert 发布的附件标注 CC BY 4.0。[论文](https://doi.org/10.1371/journal.pone.0010729) · [作者发布及许可](https://www.researchgate.net/publication/293859913_Files_S1) · [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)

`SUBTLEX-CH.zip` 是原始 Files S1 附件，SHA-256 为 `cced9cb382914b93956a24fd06c10de709d351ff4501ac94c9ab136004421f07`。[固定附件下载](https://doi.org/10.1371/journal.pone.0010729.s002)

### Rime 袖珍简化字拼音

`rime-pinyin-simp.dict.yaml` 来自 Rime 的 `pinyin_simp.dict.yaml`，上游 `AUTHORS` 将词库署名为 Android Pinyin IME 衍生作品，许可为 Apache 2.0。项目固定使用 `615f87326eb3a03bc529c1e0c63b2f6bd30fa456`，SHA-256 为 `e341598343a0f0f2035bb1aafc34a7f3bb7887deeecb3f60796262aaa2983e6b`。本项目筛选读音、补配繁体，并将词权用于读音分摊及无语料计数时的回退。[原始词库](https://github.com/rime/rime-pinyin-simp/blob/615f87326eb3a03bc529c1e0c63b2f6bd30fa456/pinyin_simp.dict.yaml) · [上游署名](https://github.com/rime/rime-pinyin-simp/blob/615f87326eb3a03bc529c1e0c63b2f6bd30fa456/AUTHORS)

另核对了标注 LGPL-3.0 的 Rime「八股文」。本次采用具有语料说明的 SUBTLEX-CH 作为主词频来源，发布的数据不含八股文词表或权重。[rime-essay 上游许可](https://github.com/rime/rime-essay/blob/master/LICENSE)

## 离线复现

在项目根目录运行以下命令，仅需 Python 3.9+ 标准库。第二条命令在内存中重建并逐字节比对，差异会返回非零退出码。

```powershell
python scripts/convert_cedict.py
python scripts/convert_cedict.py --check
```

脚本先核验三个原始快照的 SHA-256。CC-CEDICT 继续提供全部原有词条及简繁异形，拼音去声调并将 `u:` 和 `ü` 统一为 `v`。Rime 补充 1 至 4 字、字数与音节数一致且达到词频门槛的词条。门槛为 SUBTLEX-CH 整词出现至少 10 次或 Rime 原始权重至少 100。补充多字词的简体词形须为 CC-CEDICT 所缺，逐字优先按同读音的常规繁体映射，缺少同读音映射时才使用该字唯一的常规繁体。存在多个字形或无映射的词跳过。

单字有独立成词计数时，先加上该字在语料中总出现次数的 1%（向下取整），兼顾单独使用频率和词内出现频率。同一简体词的多个读音优先按 Rime 相对权重分摊 SUBTLEX-CH 整词计数。无读音参考时均摊，未被 Rime 收录的读音使用较小的回退份额。缺少整词计数时，使用折减后的 Rime 权重或 SUBTLEX-CH 字频中较大一项。基于频次的整数对数分默认从 10 起、上限 52，释义标记为异体且存在常规字形时再扣 8 分。字幕语料反映口语用字倾向，Rime 原始权重仅用作相对信号。账号学习继续在匹配评分中加上已有增量，Windows 宿主对有内置同音同字的导入单字先换算为内置分加对数增量，手动指定的单字权重和多字词权重直接覆盖。

输出 `lexicon.tsv` 为无 BOM 的 UTF-8，LF 换行，无表头，依次为拼音、简体、繁体和 i32 权重四列，以 Tab 分隔。按拼音、简体、繁体三元组去重并按 Unicode 码点顺序输出。

保留 CC-CEDICT 的 122,984 条既有记录，新增 15,327 条，其中 90 条为单字补充读音，合计 **138,311** 条。`lexicon.tsv` 的 SHA-256 为 `50e72cf2b3f23557998f42f180238d21715f2644ceebade81e131771a2ecf019`。
