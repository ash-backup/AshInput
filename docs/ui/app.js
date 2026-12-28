"use strict";
// Static, local interaction specimen. No TSF, global hotkeys or persistent storage.
const $ = (s) => document.querySelector(s);
const esc = (t) =>
  String(t).replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
  );
const paths = {
  general: "M3 6h4m4 0h10M3 12h10m4 0h4M3 18h4m4 0h10M7 4v4h4V4zM13 10v4h4v-4zM7 16v4h4v-4z",
  edit: "M14 5l5 5M4 15 16 3a2 2 0 0 1 3 0l2 2a2 2 0 0 1 0 3L9 20l-6 1zM13 21h8",
  look: "M12 2a10 10 0 1 0 0 20c4 0 1-4 2-6 1-2 8 1 8-5 0-5-5-9-10-9zM7 10h.8M11 6.5h.8M16 8h.8M7.5 15h.8",
  keys: "M4 5h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2M6 9h.1M10 9h.1M14 9h.1M18 9h.1M6 12h.1M10 12h.1M14 12h.1M18 12h.1M8 15.5h8",
  words: "M12 6q-4-3-10-1v14q6-2 10 1 4-3 10-1V5q-6-2-10 1v14",
  pending: "M12 3a9 9 0 1 1-7.8 4.5L2 10m0-5v5h5M12 7v5l4 2",
  account: "M12 12a4.5 4.5 0 1 0 0-9 4.5 4.5 0 0 0 0 9zM4 21a8 7 0 0 1 16 0",
  guide: "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zM16 8l-2.5 5.5L8 16l2.5-5.5z",
  reset: "M4 11a8.5 8.5 0 1 1 2 7M4 5v6h6",
  down: "M6 9l6 6 6-6",
  left: "M14 6l-6 6 6 6",
  right: "M10 6l6 6-6 6",
  close: "M6 6l12 12M6 18 18 6",
  check: "M4 12l5 5L20 6",
  plus: "M5 12h14M12 5v14",
  light:
    "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10zM12 1v2m0 18v2M1 12h2m18 0h2M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2",
  night: "M21 14A9.5 9.5 0 1 1 10 3 8 8 0 0 0 21 14z",
  system: "M4 3h16q2 0 2 2v11q0 1-2 1H4q-2 0-2-1V5q0-2 2-2M8 21h8M12 17v4",
  more: "M5 12h.4M12 12h.4M19 12h.4",
};
const icon = (id, size = 19) =>
  `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="${id === "more" ? 3.5 : 1.8}"><path d="${paths[id]}"/></svg>`;
const logo = `<svg aria-hidden="true" width="34" height="34" viewBox="0 0 36 36"><rect width="36" height="36" rx="10" fill="currentColor"/><g style="fill:var(--on)"><path d="M28 7C14 7 12 17 15 22Q17 16 24 11 17 19 17 23C24 23 29 18 28 7"/><path d="M8 13Q7 24 14 25L14 29H17C17 24 13 15 8 13"/></g></svg>`;
const pages = {
  general: "常规设置",
  edit: "输入与纠错",
  look: "外观与候选窗",
  keys: "快捷键",
  words: "词库与词频",
  pending: "临时词库",
  account: "账号与配置",
};
const colors = [
  ["青竹", "#08786b", "#62dac5"],
  ["湖蓝", "#2265bd", "#86bcff"],
  ["靛紫", "#6951bc", "#bdacff"],
  ["玫瑰", "#ab3964", "#ff9abb"],
  ["琥珀", "#a34e07", "#ffb675"],
  ["石墨", "#495965", "#b4c2d2"],
];
const themes = ["浅色", "深色", "跟随系统"];
const actions = ["切换中英文", "切换中英文标点", "切换简繁体", "快速切换账号", "生僻字模式", "符号面板"];
const defaults = [
  "Shift",
  "Ctrl + .",
  "Ctrl + Shift + F",
  "Ctrl + Alt + Q",
  "Ctrl + Alt + R",
  "Ctrl + Alt + S",
];
const initial = {
  theme: 0,
  color: 0,
  vertical: false,
  size: 18,
  count: 5,
  english: false,
  western: false,
  trad: false,
  tip: true,
  learn: true,
  collect: true,
  correct: false,
  predict: true,
  fuzzy: false,
  zh: true,
  n: false,
  ang: false,
};
function profile(name) {
  return { name, settings: { ...initial }, keys: [...defaults], words: [], pending: [] };
}
const profiles = [profile("示例账号"), profile("工作")];
profiles[0].words = [
  ["春风", "chun feng", 85],
  ["云端笔记", "yun duan bi ji", 70],
  ["青竹", "qing zhu", 50],
];
profiles[0].pending = [
  ["西湖漫步", "xi hu man bu", 7],
  ["晴山工作室", "qing shan gong zuo shi", 5],
  ["灵隐路", "ling yin lu", 3],
];
profiles[1].settings.color = 1;
const system = matchMedia("(prefers-color-scheme: dark)");
let active = 0,
  page = "look",
  scene = 0,
  offset = 0,
  focusIndex = 0,
  query = "",
  toastTimer;
const me = () => profiles[active],
  config = () => me().settings;
function paint(s = config()) {
  const dark = s.theme === 1 || (s.theme === 2 && system.matches);
  document.documentElement.classList.toggle("dark", dark);
  document.documentElement.style.setProperty("--accent", colors[s.color][dark ? 2 : 1]);
}
system.onchange = () => paint();
const btn = (id, label, cls = "", title = "", attrs = "") =>
  `<button type="button" data-id="${id}" class="${cls}" ${title ? `title="${esc(title)}" aria-label="${esc(title)}"` : ""} ${attrs}>${label}</button>`;
const pressed = (v) => `aria-pressed="${v}"`;
const row = (label, desc, control) =>
  `<div class="row"><div>${label}${desc ? `<p>${desc}</p>` : ""}</div>${control}</div>`;
const group = (heading, items) => `<h2>${heading}</h2><div class="box">${items}</div>`;
const segment = (id, labels, chosen) =>
  `<div class="segment">${labels.map((text, i) => btn(id + ":" + i, text, "", "", pressed(i === chosen))).join("")}</div>`;
const toggle = (key, label, desc = "", disabled = false) =>
  row(
    label,
    desc,
    btn(
      "toggle:" + key,
      "",
      "switch",
      label,
      `role="switch" aria-checked="${config()[key]}" ${disabled ? "disabled" : ""}`,
    ),
  );
const options = (key, label, values, value) =>
  `<select id="${key}" aria-label="${label}">${values.map((v, i) => `<option value="${i}" ${i === value ? "selected" : ""}>${v}</option>`).join("")}</select>`;
function toast(text) {
  clearTimeout(toastTimer);
  $("#toast").textContent = text;
  toastTimer = setTimeout(() => ($("#toast").textContent = ""), 2600);
}
function render() {
  const p = me(),
    s = p.settings;
  paint();
  $("#sidebar").innerHTML = `<div class="line brand">${logo}<span class="label">Ash输入法</span></div>
    ${btn("quick", `<span class="avatar">${esc([...p.name][0])}</span><span class="grow label"><strong>${esc(p.name)}</strong><small>本地账号</small></span><span class="label">${icon("down", 16)}</span>`, "person", "快速切换账号 · " + p.name)}
    <nav aria-label="设置分类">${Object.entries(pages)
      .map(
        ([key, label]) =>
          (key === "words" ? "<hr>" : "") +
          btn(
            "page:" + key,
            icon(key) +
              `<span class="label">${label}</span>` +
              (key === "pending" && p.pending.length
                ? `<span class="badge">${p.pending.length}</span>`
                : ""),
            "soft" + (key === page ? " selected" : ""),
            label,
            key === page ? 'aria-current="page"' : "",
          ),
      )
      .join("")}</nav>
    <div class="bottom"><hr>${btn("guide", icon("guide") + '<span class="label">设置向导</span>', "guide soft", "设置向导")}</div>`;
  const reset = ["look", "keys", "edit", "general"].includes(page)
    ? btn("restore", icon("reset", 16) + "恢复默认", "flat", "恢复本页默认设置")
    : "";
  const add =
    page === "account"
      ? btn("new", icon("plus", 16) + "新建账号", "primary")
      : page === "words"
        ? btn("add", icon("plus", 16) + "添加词条", "primary")
        : "";
  $("#content").innerHTML =
    `<header><h1 tabindex="-1">${pages[page]}</h1>${reset || add}</header>` +
    {
      look: appearance,
      general: generalPage,
      edit: editPage,
      keys: keyPage,
      words: wordPage,
      pending: pendingPage,
      account: accountPage,
    }[page](s, p);
}
const landscape = `<svg class="land" preserveAspectRatio="none" viewBox="0 0 900 222" aria-hidden="true">
  <defs><linearGradient id="mist" x2="0" y2="1"><stop stop-color="currentColor" stop-opacity=".16"/><stop offset="1" stop-color="currentColor" stop-opacity=".025"/></linearGradient>
  <path id="tree" d="M0 0l-3 8 2-1-4 7 3-1-5 8 4-1-6 9h18L3 20l4 1-5-8 3 1-4-7 2 1z"/></defs>
  <circle cx="118" cy="93" r="22" fill="#edb36d" opacity=".48"/>
  <path d="M0 131L44 112 57 114 86 99 110 115 118 113 162 137 219 105 301 151 580 140 680 121 720 134 786 100 798 102 834 79 849 91 857 89 900 122V222H0" fill="url(#mist)"/>
  <path d="M0 90L36 119 54 120 114 153 136 148 175 162 250 155 351 195 590 188 700 155 717 158 810 116 824 120 865 98 900 87V222H0" fill="url(#mist)"/>
  <path d="M0 130Q85 145 121 178T362 218L471 222H0M900 115Q830 155 803 155T715 185T503 222H900" fill="currentColor" opacity=".12"/>
  <path d="M0 159Q86 175 111 196T231 222H0M900 161Q859 162 796 198T605 222H900" fill="currentColor" opacity=".19"/>
  <g fill="currentColor" opacity=".22"><use href="#tree" transform="translate(18 125) scale(1.5)"/><use href="#tree" x="36" y="144"/><use href="#tree" transform="translate(51 158) scale(.7)"/><use href="#tree" x="865" y="145"/><use href="#tree" transform="translate(884 126) scale(1.5)"/><use href="#tree" transform="translate(850 160) scale(.7)"/></g>
  <g fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" opacity=".5"><path d="M149 81q6 0 9 4 2-6 8-7M173 69q5 0 7 3 1-4 6-5M195 78q3 0 5 2 2-3 5-3"/></g></svg>`;
const samples = [
  ["chun'feng", "春风 春峰 淳风 春丰 春凤 纯风 春枫 春锋 春封 纯峰".split(" ")],
  ["火 + 火", ["炎 yán", "焱 yàn", "燚 yì", "燊 shēn"]],
  ["常用符号", ["。", "，", "、", "！", "？", "……", "——", "“”", "《》", "；"]],
  ["联想 · 春风", ["拂面", "又绿", "十里", "化雨", "得意", "如沐", "吹", "里"]],
];
let symbolPage = 0;
const symbols = [
  samples[2],
  ["中文标点", ["，", "。", "、", "；", "：", "？", "！", "“”", "‘’", "《》", "（）", "……", "——"]],
  ["数学", ["±", "×", "÷", "≠", "≈", "≤", "≥", "∞", "√", "∑"]],
  ["特殊符号", ["★", "☆", "●", "◆", "→", "℃", "￥", "®", "©", "✓"]],
];
function sampleData() {
  const s = { ...config(), ...demo };
  const [code, raw] = scene === 2 ? symbols[symbolPage] : samples[scene];
  const words = s.trad
    ? raw.map((t) =>
        t.replace(
          /[风凤纯枫锋绿]/g,
          (c) => ({ 风: "風", 凤: "鳳", 纯: "純", 枫: "楓", 锋: "鋒", 绿: "綠" })[c],
        ),
      )
    : raw;
  return { code, list: words.slice(offset, offset + s.count), next: offset + s.count < words.length };
}
function candidate(s) {
  const { code, list, next } = sampleData();
  const modes = [
    ["english", s.english ? "英" : "中", "切换中英文"],
    ["western", s.western ? ". ," : "。，", "切换标点"],
    ["trad", s.trad ? "繁" : "简", "切换简繁体"],
  ];
  const categories =
    scene === 2 ? segment("symbol", ["常用", "中文标点", "数学", "特殊符号"], symbolPage) : "";
  return (
    categories +
    `<div class="candidate" style="--size:${s.size}px" tabindex="0" aria-label="候选窗示例，方向键选择，空格确认">
    <div class="code spread"><span class="pinyin">${code}</span><div class="tools">${modes.map(([key, value, label]) => btn("demo:" + key, value, "", label)).join("")}${btn("modes", icon("more", 16), "", "更多输入模式")}</div></div>
    <div class="options ${s.vertical ? "vertical" : ""}">${list
      .map((w, i) => {
        const [word, sound] = w.split(" ");
        return btn(
          "pick:" + i,
          `<small>${i + 1}</small><span>${word}${sound ? `<span class="reading">${sound}</span>` : ""}</span>`,
          "",
          "",
          pressed(i === focusIndex),
        );
      })
      .join(
        "",
      )}<div class="line arrows">${btn("prev", icon("left", 17), "", "上一页", offset ? "" : "disabled")}${btn("next", icon("right", 17), "", "下一页", next ? "" : "disabled")}</div></div></div>`
  );
}
function appearance(s) {
  const modeCards = themes
    .map((name, i) => {
      const type = ["light", "night", "system"][i];
      return btn(
        "theme:" + i,
        `<span class="mini ${type}"><svg viewBox="0 0 220 78" preserveAspectRatio="none" aria-hidden="true"><path d="M0 46Q47 65 116 38T220 16V78H0" fill="currentColor" opacity=".36"/><path d="M0 25Q74 39 111 61T220 27V78H0" fill="currentColor" opacity=".35"/></svg>${i !== 1 ? "<i></i>" : ""}${i !== 0 ? '<i class="black"></i>' : ""}</span><span class="spread"><span class="line">${icon(type, 17)}${name}</span><span class="check">${icon("check", 14)}</span></span>`,
        "theme",
        "",
        pressed(s.theme === i),
      );
    })
    .join("");
  const swatches = colors
    .map(([name, light, dark], i) =>
      btn(
        "color:" + i,
        i === s.color ? icon("check", 16) : "",
        "swatch",
        name,
        `style="--color:${document.documentElement.classList.contains("dark") ? dark : light}" ${pressed(i === s.color)}`,
      ),
    )
    .join("");
  return (
    `<section class="stage">${landscape}<div class="spread"><span class="line preview-label">实时预览</span>${segment("scene", ["拼音", "生僻字", "符号", "联想"], scene)}</div><div class="display">${candidate({ ...s, ...demo })}</div></section>
    <h2>主题模式</h2><div class="themes">${modeCards}</div><h2>皮肤配色</h2><div class="box">${row("主题色　<span class='muted'>" + colors[s.color][0] + "</span>", "", `<div class="swatches">${swatches}</div>`)}</div>` +
    group(
      "候选窗设置",
      row("排列方式", "", segment("vertical", ["横排", "竖排"], Number(s.vertical))) +
        row(
          "每页候选数",
          "",
          options(
            "count",
            "每页候选数",
            Array.from({ length: 7 }, (_, i) => i + 3 + " 个"),
            s.count - 3,
          ),
        ) +
        row(
          "候选字号",
          "",
          options(
            "size",
            "候选字号",
            [16, 18, 20, 22, 24].map((n) => n + " DIP"),
            (s.size - 16) / 2,
          ),
        ),
    )
  );
}
let demo = {};
function generalPage(s, p) {
  const mode = (id, label, values) => row(label, "", segment(id, values, Number(s[id])));
  return (
    group(
      "默认输入状态",
      mode("english", "中英文", ["中文", "英文"]) +
        mode("western", "标点样式", ["中文标点", "英文标点"]) +
        mode("trad", "字形", ["简体", "繁体"]) +
        toggle("tip", "显示模式提示", "切换后在光标附近短暂显示状态"),
    ) +
    group(
      "输入工具",
      row("生僻字", "输入组成部分，如 huo huo，查看汉字与读音", btn("preview:1", "查看示例")) +
        row("符号面板", "常用、中文标点、数学与特殊符号", btn("preview:2", "查看示例")) +
        row("当前账号", esc(p.name) + " · 仅影响此账号", btn("quick", "切换账号")),
    )
  );
}
function editPage(s) {
  return (
    group(
      "拼音输入",
      toggle("correct", "拼音纠错", "保留原拼写，在纠错候选旁标明建议拼音") +
        toggle("predict", "上屏后联想", "按 Esc 退出联想，继续输入可直接开始下一段") +
        toggle("learn", "自动调整词频", "优先显示当前账号经常选用的词条"),
    ) +
    group(
      "模糊音",
      toggle("fuzzy", "启用模糊音", "可同时启用多组发音") +
        toggle("zh", "平翘舌音", "z / zh、c / ch、s / sh", !s.fuzzy) +
        toggle("n", "鼻音与边音", "n / l", !s.fuzzy) +
        toggle("ang", "前后鼻音", "an / ang、en / eng、in / ing", !s.fuzzy),
    ) +
    group("词库", row("自定义词频", "手动设置词条的优先级", btn("page:words", "管理词条")))
  );
}
function keyPage(s, p) {
  return (
    '<div class="note">选择“编辑”后按下新的组合键。快捷键仅用于当前账号，原型不会注册系统热键。</div><div class="box">' +
    actions
      .map((name, i) =>
        row(
          name,
          "",
          `<div class="tools"><kbd>${p.keys[i] || "未设置"}</kbd>${btn("key:" + i, "编辑", "", name + " · 编辑")}</div>`,
        ),
      )
      .join("") +
    "</div>"
  );
}
function wordList() {
  return (
    me()
      .words.map(([word, py, freq], i) => [word, py, freq, i])
      .filter(([word, py]) =>
        (word + py).replaceAll(" ", "").includes(query.toLowerCase().replaceAll(" ", "")),
      )
      .sort((a, b) => b[2] - a[2])
      .map(([word, py, freq, i]) =>
        row(
          "<strong>" + esc(word) + "</strong>",
          esc(py),
          `<div class="tools"><span class="tag">词频 ${freq}</span>${btn("word:" + i, "编辑", "", word + " · 编辑")}${btn("remove:" + i, "删除", "flat danger", word + " · 删除")}</div>`,
        ),
      )
      .join("") ||
    `<p class="empty">${query ? "没有匹配词条，请更换关键词。" : "还没有用户词条，添加词条或从临时词库确认加入。"}</p>`
  );
}
function wordPage(s, p) {
  return (
    `<div class="tools"><input id="query" class="grow" type="search" aria-label="搜索词条或拼音" placeholder="搜索词条或拼音" value="${esc(query)}">${btn("page:pending", "临时词库 (" + p.pending.length + ")")}</div>
  <div class="dictionary-heading"><h2>用户词库 · ${p.words.length}</h2>${btn("googleImport", "导入 Google 拼音词库…")}</div>
  <div class="box" id="results">${wordList()}</div>` +
    group("词频学习", toggle("learn", "自动调整词频", "手动词频范围 1–100，数值越大排序越靠前"))
  );
}
function pendingPage(s, p) {
  return `<div class="box">${toggle("collect", "自动收集临时词", "只保存在此账号中，确认后才加入用户词库")}</div>
    <h2>待确认 · ${p.pending.length}</h2><div class="box">${p.pending.map(([word, py, count], i) => row("<strong>" + esc(word) + "</strong>", esc(py) + " · 使用 " + count + " 次", `<div class="tools">${btn("ignore:" + i, "忽略", "flat")}${btn("approve:" + i, "确认加入", "primary", word + " · 确认加入")}</div>`)).join("") || '<p class="empty">暂时没有待确认的词条。</p>'}</div>
    <h2>已确认的词条</h2>${btn("page:words", "查看用户词库")}`;
}
function accountPage(s, p) {
  return (
    '<div class="note">本地账号分别保存设置、快捷键、用户词库和词频。原型数据仅保留到本页刷新。</div><div class="box">' +
    profiles
      .map((user, i) =>
        row(
          `<div class="line"><span class="avatar">${esc([...user.name][0])}</span><strong>${esc(user.name)}</strong></div>`,
          "",
          i === active ? '<span class="tag">当前账号</span>' : btn("switch:" + i, "切换"),
        ),
      )
      .join("") +
    "</div>" +
    group(
      "配置迁移",
      row("导出配置", "从“" + esc(p.name) + "”选择数据，临时词不导出", btn("export", "导出…")) +
        row("导入配置", "读取原型 JSON，预览后另存为新账号", btn("import", "导入…")),
    )
  );
}
const popup = $("#popup");
function modal(title, body, buttons = "", dismiss = "close") {
  popup.innerHTML = `<header><h2 id="dialog-title">${title}</h2>${btn(dismiss, icon("close"), "flat", "关闭")}</header>${body}<div id="message" role="alert"></div>${buttons ? `<footer>${buttons}</footer>` : ""}`;
  if (!popup.open) popup.showModal();
  (popup.querySelector("[autofocus]") || popup.querySelector("button")).focus();
}
const footer = (id, text) => btn("close", "取消") + btn(id, text, "primary");
const fail = (msg) => ($("#message").textContent = msg);
const textField = (id, label, value = "", limit = 40) =>
  `<label>${label}<input type="text" autocomplete="off" id="${id}" maxlength="${limit}" value="${esc(value)}"></label>`;
const nameField = (value = "") => textField("username", "账号名称", value, 16);
const validName = (name, except = -1) =>
  name.length > 0 &&
  name.length <= 16 &&
  !profiles.some((p, i) => i !== except && p.name.toLowerCase() === name.toLowerCase());
const validFreq = (n) => Number.isInteger(n) && n >= 1 && n <= 100;
const validEntry = ([word, py, n]) =>
  typeof word === "string" &&
  word.length <= 40 &&
  !!word.trim() &&
  typeof py === "string" &&
  py.length <= 120 &&
  py.split(" ").every((t) => t.length <= 6) &&
  py.replaceAll(" ", "").length <= 64 &&
  /^[a-zü]+( [a-zü]+)*$/i.test(py) &&
  validFreq(n);
function wordForm(i, approval) {
  const [word, py, freq] = (approval ? me().pending : me().words)[i] || ["", "", 50];
  modal(
    approval ? "确认加入用户词库" : i < 0 ? "添加词条" : "编辑词条",
    textField("term", "词条", word) +
      textField("py", "拼音（音节间用空格）", py, 120) +
      `<label>词频（1–100）<input id="freq" type="number" min="1" max="100" value="${approval ? 50 : freq}"></label><p>同一词条的不同读音共用词频。</p>`,
    footer((approval ? "accept:" : "saveWord:") + i, approval ? "加入用户词库" : "保存"),
  );
}
function saveWord(i, approval) {
  const word = $("#term").value.trim(),
    py = normalizePy($("#py").value),
    freq = Number($("#freq").value);
  if (!validEntry([word, py, freq]))
    return fail(
      "请填写词条与 1–100 的整数词频。拼音按空格分隔，每音节 1–6 个字母，共不超过 64 个字母。",
    );
  const list = me().words;
  if (list.some(([w, p], j) => w === word && p === py && (approval || j !== i)))
    return fail("该词条和拼音已存在，可到用户词库编辑。");
  if (approval || i < 0) list.push([word, py, freq]);
  else list[i] = [word, py, freq];
  for (const entry of list) if (entry[0] === word) entry[2] = freq;
  if (approval) me().pending.splice(i, 1);
  query = "";
  complete(approval ? "已加入用户词库" : "词条已保存");
}
const googleExample = [
  "春风\t900\tchun feng",
  "山间邮局 15 shan'jian'you'ju",
  "白露 bai lu",
  "白露 20 BAI LU",
  "缺少拼音",
].join("\n");
let googleDraft, googleReadRequest;

function googleTargetField(target) {
  return `<label>目标账号 · 用户词库${options(
    "google-target",
    "目标账号",
    profiles.map((p) => esc(p.name) + (p === me() ? "（当前）" : "")),
    profiles.indexOf(target),
  )}</label>`;
}

function googleSource(target = me()) {
  googleDraft = undefined;
  modal(
    "导入 Google 拼音词库",
    '<p>选择 Google 拼音导出的用户词典文本（.txt 或 .dic），最多 1 MiB。文件在本地读取并预览。</p>' +
      googleTargetField(target) +
      '<label>词库文件<input id="google-file" type="file" accept=".txt,.dic" autofocus></label>' +
      '<p id="google-reading" role="status"></p>',
    btn("cancelGoogle", "取消") + btn("sampleGoogle", "使用示例词库"),
    "cancelGoogle",
  );
}

function googlePlan(source, target) {
  const added = [],
    duplicates = [],
    invalid = [],
    weights = new Map(target.words.map(([word, , weight]) => [word, weight])),
    existing = new Set(target.words.map(([word, py]) => JSON.stringify([word, normalizePy(py)]))),
    seen = new Set();
  for (const [index, text] of source.split(/\r\n?|\n/).entries()) {
    const line = index + 1;
    if (!text.trim()) continue;
    const match = text.trim().match(/^(\S+)[ \t]+(?:\d+[ \t]+)?(.+)$/);
    const word = match?.[1] || "";
    const py = match ? normalizePy(match[2].replace(/[ \t']+/g, " ")) : "";
    const entry = [word, py, weights.get(word) ?? 50];
    if (!validEntry(entry)) {
      invalid.push({ line, label: "词条或拼音格式不符" });
      continue;
    }
    const key = JSON.stringify([word, py]);
    const label = word + " · " + py;
    if (existing.has(key) || seen.has(key)) {
      duplicates.push({ line, label: label + (existing.has(key) ? "（目标词库已有）" : "（文件内重复）") });
    } else {
      added.push({ line, label, entry });
      seen.add(key);
    }
  }
  return { added, duplicates, invalid };
}

async function googleRead(file, sample = false) {
  const request = (googleReadRequest = Symbol());
  const input = $("#google-file");
  const reading = $("#google-reading");
  const fileSelection = input.files[0];
  reading.textContent = "";
  fail("");
  if (!file) return;
  if (!sample && !/\.(txt|dic)$/i.test(file.name))
    return fail("请选择 .txt 或 .dic 用户词典。账号配置 JSON 请到「账号与配置」导入。");
  if (file.size > 1048576) return fail("文件超过 1 MiB，请拆分后重选。");
  reading.textContent = "正在读取词库…";
  const stillSelected = () =>
    googleReadRequest === request && popup.open && input.isConnected && input.files[0] === fileSelection;
  try {
    const bytes = new Uint8Array(await file.arrayBuffer());
    if (!stillSelected()) return;
    const encoding = bytes[0] === 255 && bytes[1] === 254
      ? "utf-16le"
      : bytes[0] === 254 && bytes[1] === 255
        ? "utf-16be"
        : "utf-8";
    const source = new TextDecoder(encoding, { fatal: true }).decode(bytes);
    if (source.includes("\0")) throw Error();
    if (source.split(/\r\n?|\n/).filter((line) => line.trim()).length > 1000) {
      return fail("文件超过 1000 个非空行，请拆分后重选。");
    }
    const target = profiles[Number($("#google-target").value)];
    googleDraft = { name: file.name, source, target, sample };
    modal(
      "预览 Google 拼音词库",
      `<p class="dictionary-file">文件 <strong>${esc(file.name)}</strong></p>` + googleTargetField(target) +
        '<div id="google-stats" class="dictionary-stats" role="status"></div><div id="google-preview"></div>' +
        (sample ? '<label class="choice"><input type="checkbox" id="google-fail">模拟保存失败（仅示例词库）</label>' : ""),
      btn("cancelGoogle", "取消") + btn("replaceGoogle", "更换文件") +
        btn("saveGoogle", "确认导入", "primary"),
      "cancelGoogle",
    );
    googlePreview();
    $("#google-target").focus();
  } catch {
    if (stillSelected()) fail("无法读取词库。请选择 UTF-8 或带 BOM 的 UTF-16 用户词典文本。");
  } finally {
    if (stillSelected()) reading.textContent = "";
  }
}

function googlePreview() {
  const { source, target } = googleDraft;
  const plan = googlePlan(source, target);
  const groups = [
    ["新增", plan.added, "将加入", true],
    ["重复", plan.duplicates, "保留已有项"],
    ["异常", plan.invalid, "跳过"],
  ];
  $("#google-stats").innerHTML =
    groups.map(([title, rows, action]) => `<div><strong>${rows.length}</strong><span>${title} · ${action}</span></div>`).join("");
  $("#google-preview").innerHTML =
    '<p>新词使用默认词频 50，同词的新读音沿用目标词库的现有词频。</p>' +
    groups.filter(([, rows]) => rows.length).map(([title, rows, , open]) =>
      `<details ${open ? "open" : ""}><summary>${title}明细${rows.length > 3 ? "（前 3 条）" : ""}</summary>
        <ul>${rows.slice(0, 3).map(({ line, label }) => `<li>第 ${line} 行 · ${esc(label)}</li>`).join("")}</ul></details>`,
    ).join("") +
    (plan.added.length ? "" : '<p class="note">没有可新增的词条，请更换文件或目标账号。</p>');
  $('[data-id="saveGoogle"]').disabled = !plan.added.length;
}

function saveGoogle() {
  const { target, source } = googleDraft;
  const { added, duplicates, invalid } = googlePlan(source, target);
  if (!added.length) return;
  if ($("#google-fail")?.checked) {
    return fail(`导入失败，未写入“${target.name}”的用户词库。取消模拟失败后可再次确认。`);
  }
  target.words = target.words.concat(added.map(({ entry }) => entry));
  if (target === me()) query = "";
  render();
  modal(
    "Google 拼音词库导入成功",
    `<p>已向“${esc(target.name)}”的用户词库新增 ${added.length} 条。跳过重复 ${duplicates.length} 条、异常 ${invalid.length} 条。</p>`,
    btn("finishGoogle", "完成", "primary", "", "autofocus"),
    "finishGoogle",
  );
}
let recording = null,
  chord = "";
function recordKey(event) {
  event.preventDefault();
  if (["Control", "Alt", "Meta"].includes(event.key)) return;
  const letter = event.code.replace(/^Key|^Digit/, "").replace(/^Period$/, ".");
  chord =
    event.key === "Shift" && !event.ctrlKey && !event.altKey && !event.metaKey
      ? "Shift"
      : [
          event.ctrlKey && "Ctrl",
          event.altKey && "Alt",
          event.shiftKey && "Shift",
          event.metaKey && "Win",
          letter,
        ]
          .filter(Boolean)
          .join(" + ");
  $("#capture").textContent = chord;
  const conflict = me().keys.indexOf(chord);
  const error = !validChord(chord)
    ? "请用 Ctrl 或 Alt 搭配字母、数字或句点，避开系统快捷键。"
    : conflict >= 0 && conflict !== recording
      ? "与“" + actions[conflict] + "”冲突，请更换组合。"
      : "";
  fail(error);
  popup.querySelector('[data-id="bind"]').disabled = !!error;
}
const validChord = (x) =>
  typeof x === "string" &&
  (x === "Shift" || /^(Ctrl \+ (Alt \+ )?|Alt \+ )(Shift \+ )?[A-Z0-9.]$/.test(x));
let draft, importData;
const exportSections = { settings: "输入设置与外观", keys: "快捷键", words: "用户词库与手动词频" };
function download() {
  const data = { format: "ime-ui-demo-v1", name: me().name };
  for (const key of Object.keys(exportSections)) if ($("#out-" + key).checked) data[key] = me()[key];
  if (Object.keys(data).length === 2) return fail("请至少选择一项。");
  const link = document.createElement("a");
  link.href = URL.createObjectURL(
    new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }),
  );
  link.download = "ime-ui-demo.json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 3000);
  complete("已请求下载配置文件");
}
const normalizePy = (p) => p.trim().toLowerCase().replaceAll("ü", "v").replace(/ +/g, " ");
function parseData(json) {
  const raw = JSON.parse(json),
    out = profile("");
  if (
    !raw ||
    raw.format !== "ime-ui-demo-v1" ||
    typeof raw.name !== "string" ||
    !Object.keys(exportSections).some((k) => k in raw)
  )
    throw Error();
  out.name = raw.name.slice(0, 12) + " 副本";
  if ("settings" in raw) {
    const s = raw.settings;
    for (const [key, base] of Object.entries(initial)) {
      if (typeof s[key] !== typeof base) throw Error();
      out.settings[key] = s[key];
    }
    if (
      ![0, 1, 2].includes(s.theme) ||
      !colors[s.color] ||
      ![16, 18, 20, 22, 24].includes(s.size) ||
      !Number.isInteger(s.count) ||
      s.count < 3 ||
      s.count > 9
    )
      throw Error();
  }
  if ("keys" in raw) {
    const keys = raw.keys;
    if (
      !Array.isArray(keys) ||
      keys.length !== actions.length ||
      keys.some((k) => k !== "" && !validChord(k)) ||
      new Set(keys.filter(Boolean)).size !== keys.filter(Boolean).length
    )
      throw Error();
    out.keys = keys;
  }
  if ("words" in raw) {
    const items = raw.words;
    if (
      !Array.isArray(items) ||
      items.length > 1000 ||
      items.some((a) => !Array.isArray(a) || a.length !== 3 || !validEntry(a))
    )
      throw Error();
    out.words = items.map(([w, py, n]) => [w.trim(), normalizePy(py), n]);
    const weights = new Map(out.words.map(([w, , n]) => [w, n]));
    if (out.words.some(([w, , n]) => n !== weights.get(w))) throw Error();
    if (new Set(out.words.map(([w, p]) => JSON.stringify([w, p]))).size !== items.length) throw Error();
  }
  return [
    out,
    Object.keys(exportSections)
      .filter((k) => k in raw)
      .map((k) => exportSections[k])
      .join("、"),
  ];
}
async function loadFile(input) {
  const file = input.files[0];
  if (!file) return;
  if (file.size > 1048576) return fail("演示文件上限为 1 MiB，请重新选择。");
  try {
    const [data, parts] = parseData(await file.text());
    if (!popup.open || !input.isConnected || input.files[0] !== file) return;
    importData = data;
    modal(
      "预览账号配置",
      `<div class="note">${parts} · 共 ${data.words.length} 个用户词条。未导入的项目将使用默认值。</div>` +
        nameField(data.name),
      footer("confirmImport", "创建新账号"),
    );
  } catch {
    if (input.isConnected) fail("配置无效或版本不兼容。请选择本原型导出的 JSON，最多 1000 个词条。");
  }
}
function wizard(step) {
  const s = draft.settings;
  const screens = [
    [
      "欢迎使用 Ash输入法",
      "<p>为本地账号设置输入偏好。完成前可以随时退出，已有词条会保留。</p>" + nameField(draft.name),
    ],
    [
      "设置输入习惯",
      `<label>默认语言${options("lang", "默认语言", ["中文", "英文"], Number(s.english))}</label>
      <label>字形${options("script", "字形", ["简体", "繁体"], Number(s.trad))}</label>
      <label>临时词收集${options("learning", "临时词收集", ["关闭", "开启，确认后加入词库"], Number(s.collect))}</label>`,
    ],
    [
      "选择外观",
      `<label>主题模式${options("scheme", "主题模式", themes, s.theme)}</label><label>皮肤配色${options(
        "palette",
        "皮肤配色",
        colors.map((a) => a[0]),
        s.color,
      )}</label><p>主题会即时预览。退出向导可还原。</p>`,
    ],
    [
      "确认设置",
      `<div class="box">${row("本地账号", "", esc(draft.name))}${row("启动时", "", (s.english ? "英文" : "中文") + " · " + (s.trad ? "繁体" : "简体"))}${row("收集临时词", "", s.collect ? "开启" : "关闭")}${row("外观", "", themes[s.theme] + " · " + colors[s.color][0])}</div><p>试打时可用 Win + 空格 切换系统输入法。本原型不会安装输入法。</p>`,
    ],
  ];
  modal(
    screens[step][0],
    `<span class="tag">第 ${step + 1} / 4 步</span>` + screens[step][1],
    (step === 0 ? btn("close", "暂不设置") : btn("back:" + (step - 1), "上一步")) +
      btn("step:" + step, step === 3 ? "完成" : "下一步", "primary"),
  );
}
function wizardMove(step, next) {
  if (step === 0) {
    draft.name = $("#username").value.trim();
    if (!validName(draft.name, active)) return fail("请输入不重复的账号名称（1–16 字）。");
  }
  if (step === 1)
    Object.assign(draft.settings, {
      english: !!+$("#lang").value,
      trad: !!+$("#script").value,
      collect: !!+$("#learning").value,
    });
  if (step === 3 && next === 4) {
    profiles[active] = draft;
    demo = {};
    complete("设置已应用到当前账号");
  } else wizard(next);
}
const ranges = {
  look: ["theme", "color", "size", "count", "vertical"],
  general: ["english", "western", "trad", "tip"],
  edit: ["correct", "predict", "learn", "fuzzy", "zh", "n", "ang"],
};
function resetSample() {
  offset = focusIndex = 0;
}
let opener = "";
function complete(message) {
  popup.close();
  render();
  const target = [...document.querySelectorAll("main button,aside button")].find(
    (b) => b.dataset.id === opener,
  );
  (target || $("h1")).focus({ preventScroll: true });
  toast(message);
}
function navigate(target) {
  popup.close();
  page = target;
  query = "";
  demo = {};
  resetSample();
  render();
  window.scrollTo(0, 0);
  $("h1").focus({ preventScroll: true });
}
function refresh(id) {
  render();
  document.querySelector(`button[data-id="${id}"]:enabled`)?.focus({ preventScroll: true });
}
function switchUser(i) {
  active = i;
  scene = 0;
  navigate(page);
  toast("已切换到 " + me().name);
}
function confirmRemoval(id, title, name, detail) {
  modal(title, `<p>“${esc(name)}”${detail}</p>`, footer(id, "确定"));
}
function dispatch(id) {
  const [a, value] = id.split(":"),
    i = Number(value),
    p = me(),
    s = p.settings;
  switch (a) {
    case "close":
      popup.close();
      break;
    case "page":
      navigate(value);
      break;
    case "preview":
      scene = i;
      navigate("look");
      break;
    case "scene":
      scene = i;
      demo = {};
      resetSample();
      refresh(id);
      break;
    case "symbol":
      symbolPage = i;
      resetSample();
      refresh(id);
      break;
    case "modes":
      modal(
        "输入工具",
        ["拼音", "生僻字", "符号", "联想"].map((name, j) => btn("preview:" + j, name, "pick")).join("") +
          btn("quick", "切换账号", "pick") +
          btn("page:general", "常规设置", "pick"),
      );
      break;
    case "demo":
      demo[value] = !(demo[value] ?? s[value]);
      refresh(id);
      toast(
        "仅预览 · " +
          {
            english: demo[value] ? "英文" : "中文",
            western: demo[value] ? "英文标点" : "中文标点",
            trad: demo[value] ? "繁体" : "简体",
          }[value],
      );
      break;
    case "toggle":
      s[value] = !s[value];
      refresh(id);
      break;
    case "theme":
    case "color":
      s[a] = i;
      refresh(id);
      break;
    case "english":
    case "western":
    case "trad":
    case "vertical":
      s[a] = !!i;
      refresh(id);
      break;
    case "next":
    case "prev":
      if ((a === "next" && !sampleData().next) || (a === "prev" && !offset)) return;
      offset += (a === "next" ? 1 : -1) * s.count;
      focusIndex = 0;
      render();
      $(".candidate").focus({ preventScroll: true });
      break;
    case "pick": {
      const word = sampleData().list[i];
      if (!word) return;
      focusIndex = i;
      render();
      $(".candidate").focus({ preventScroll: true });
      toast("模拟上屏 · " + word.split(" ")[0]);
      break;
    }
    case "restore":
      modal(
        "恢复本页默认设置",
        `<p>将恢复“${esc(p.name)}”的${pages[page]}。其他账号与词条保持不变。</p>`,
        footer("reset", "恢复默认"),
      );
      break;
    case "reset":
      if (page === "keys") p.keys = [...defaults];
      else for (const key of ranges[page]) s[key] = initial[key];
      demo = {};
      resetSample();
      complete("已恢复本页默认设置");
      break;
    case "quick":
      modal(
        "快速切换账号",
        profiles
          .map((user, j) =>
            btn(
              "switch:" + j,
              `<span class="avatar">${esc([...user.name][0])}</span>${esc(user.name)}${j === active ? icon("check", 16) : ""}`,
              "pick" + (j === active ? " selected-row" : ""),
            ),
          )
          .join(""),
        btn("page:account", "管理账号"),
      );
      break;
    case "switch":
      switchUser(i);
      break;
    case "new":
      modal(
        "新建本地账号",
        nameField() + "<p>使用默认设置和空词库。</p>",
        footer("create", "创建并切换"),
      );
      break;
    case "create":
    case "confirmImport": {
      const name = $("#username").value.trim();
      if (!validName(name)) return fail("请输入不重复的账号名称（1–16 字）。");
      profiles.push(a === "create" ? profile(name) : { ...importData, name });
      switchUser(profiles.length - 1);
      break;
    }
    case "add":
      wordForm(-1, false);
      break;
    case "word":
    case "approve":
      wordForm(i, a === "approve");
      break;
    case "saveWord":
    case "accept":
      saveWord(i, a === "accept");
      break;
    case "ignore":
      confirmRemoval(
        "drop:" + i,
        "忽略该临时词",
        p.pending[i][0],
        "将从待确认列表移除，以后仍可能收集。",
      );
      break;
    case "remove":
      confirmRemoval("delete:" + i, "删除用户词条", p.words[i][0], "及手动词频会被移除。");
      break;
    case "drop":
      p.pending.splice(i, 1);
      complete("已忽略");
      break;
    case "delete":
      p.words.splice(i, 1);
      complete("已删除词条");
      break;
    case "key":
      recording = i;
      chord = "";
      modal(
        "编辑 · " + actions[i],
        '<p>焦点在录制框内时按组合键，或单按 Shift。Esc 取消。</p><div tabindex="0" id="capture" autofocus>请按下按键</div>',
        btn("clear", "清除") + btn("close", "取消") + btn("bind", "保存", "primary", "", "disabled"),
      );
      break;
    case "bind":
    case "clear":
      p.keys[recording] = a === "clear" ? "" : chord;
      complete("快捷键已更新");
      break;
    case "export":
      modal(
        "导出配置",
        "<p>下载的 JSON 为明文，请妥善保管包含个人词条的文件。</p>" +
          Object.entries(exportSections)
            .map(
              ([k, v]) =>
                `<label class="choice"><input type="checkbox" id="out-${k}" checked>${v}</label>`,
            )
            .join(""),
        footer("download", "导出文件"),
      );
      break;
    case "download":
      download();
      break;
    case "import":
      modal(
        "导入配置",
        '<p>请选择此原型导出的 JSON，文件会在本地校验。</p><label>配置文件<input type="file" id="upload" accept=".json"></label>',
        btn("close", "取消"),
      );
      break;
    case "googleImport":
      googleSource();
      break;
    case "sampleGoogle":
      googleRead(new File([googleExample], "google-pinyin-demo.txt"), true);
      break;
    case "replaceGoogle":
      googleSource(googleDraft.target);
      break;
    case "saveGoogle":
      saveGoogle();
      break;
    case "cancelGoogle":
      popup.close();
      toast("已取消词库导入，未写入词条。");
      break;
    case "finishGoogle":
      popup.close();
      $('[data-id="googleImport"]').focus({ preventScroll: true });
      break;
    case "guide":
      draft = structuredClone(p);
      wizard(0);
      break;
    case "step":
      wizardMove(i, i + 1);
      break;
    case "back":
      wizardMove(i + 1, i);
      break;
  }
}
popup.addEventListener("cancel", (event) => {
  const dismiss = popup.querySelector('header [data-id="cancelGoogle"], header [data-id="finishGoogle"]');
  if (dismiss) {
    event.preventDefault();
    dispatch(dismiss.dataset.id);
  }
});
popup.addEventListener("close", () => {
  recording = null;
  if (!popup.open) googleDraft = undefined;
  paint();
});
document.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-id]");
  if (button && !button.disabled) {
    if (!popup.open) opener = button.dataset.id;
    dispatch(button.dataset.id);
  }
});
document.addEventListener("change", (event) => {
  const field = event.target,
    id = field.id;
  if (id === "upload") return loadFile(field);
  if (id === "google-file") return googleRead(field.files[0]);
  if (id === "google-target" && googleDraft) {
    googleDraft.target = profiles[Number(field.value)];
    fail("");
    return googlePreview();
  }
  if (id === "scheme" || id === "palette") {
    draft.settings[id === "scheme" ? "theme" : "color"] = Number(field.value);
    paint(draft.settings);
  }
  if (id === "count" || id === "size") {
    config()[id] = id === "count" ? Number(field.value) + 3 : 16 + 2 * Number(field.value);
    resetSample();
    render();
    $("#" + id).focus({ preventScroll: true });
  }
});
document.addEventListener("input", (event) => {
  if (event.target.id === "query") {
    query = event.target.value;
    $("#results").innerHTML = wordList();
  }
});
document.addEventListener("keydown", (event) => {
  if (event.isComposing) return;
  if (event.target.id === "capture" && !["Escape", "Tab"].includes(event.key)) {
    if (event.key === "Enter" && !popup.querySelector('[data-id="bind"]').disabled) {
      event.preventDefault();
      dispatch("bind");
      return;
    }
    return recordKey(event);
  }
  if (!event.target.matches(".candidate")) return;
  if (event.ctrlKey || event.altKey || event.metaKey) return;
  const key = event.key,
    list = sampleData().list;
  if (["ArrowLeft", "ArrowUp", "ArrowRight", "ArrowDown"].includes(key)) {
    const change = ["ArrowLeft", "ArrowUp"].includes(key) ? -1 : 1;
    focusIndex = (focusIndex + change + list.length) % list.length;
    render();
    $(".candidate").focus({ preventScroll: true });
  } else if (key === "PageDown" || key === "PageUp") dispatch(key === "PageDown" ? "next" : "prev");
  else if (key === " " || key === "Enter") dispatch("pick:" + focusIndex);
  else if (/^[1-9]$/.test(key)) dispatch("pick:" + (Number(key) - 1));
  else if (key === "Escape") {
    resetSample();
    demo = {};
    render();
  } else return;
  event.preventDefault();
});
render();
