# 手写匹配数据与识别代码

## 笔画模板

`mmah.bin` 原样取自 [gugray/hanzi_lookup 的 hanzi_lookup/data](https://github.com/gugray/hanzi_lookup/blob/01f90c3ab99a8fadf0696c28e5eb097223c500db/hanzi_lookup/data/mmah.bin)，共 9,507 个字符。SHA-256 为 `036df8d458e9cf23e6d317b089953a9d8d8b67e18a5f5e6f7866213256853b29`。

数据来自 [HanziLookupJS](https://github.com/gugray/HanziLookupJS) 的 `mmah.json`，由 Shaunak Kishore 的 [Make Me a Hanzi](https://github.com/skishore/makemeahanzi) 笔画数据生成，源字体为 Arphic PL KaitiM GB 和 Arphic PL UKai。字体版权归 Arphic Technology Co., Ltd. 所有。模板按 [Arphic Public License](LICENSE-APL.txt) 分发。

## 识别实现

[原生 Rust 识别模块](../../crates/pinyin-handwriting/) 于 2027-01-02 改编自 [gugray 的 hanzi_lookup](https://github.com/gugray/hanzi_lookup/tree/01f90c3ab99a8fadf0696c28e5eb097223c500db/hanzi_lookup/src)，上游基于 Jordan Kiang 的 HanziLookup。该模块采用 [GNU LGPL 3.0](LICENSE-LGPL.txt)，另见 [GNU GPL 3.0](../../LICENSE)。

保留按笔画转折、方向、长度和位置进行序列匹配的思路。原生版直接读取嵌入的模板，省去浏览器和 WebAssembly 接口。针对鼠标输入增加抖动过滤和单点笔画处理，调整笔数容差，使用滚动数组计算对齐得分。单字最多处理 48 笔、64 个笔段。

分发时保留此说明、上述许可和模板。Windows 构建脚本将这些文件放在安装目录的 `data/handwriting` 下，根目录另含 GPL 全文。运行时不需联网或指定外部数据路径。
