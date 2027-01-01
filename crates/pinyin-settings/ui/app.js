(() => {
  "use strict";
  const $ = (selector, root = document) => root.querySelector(selector);
  const sidebar = $("#sidebar");
  const content = $("#content");
  const popup = $("#popup");
  const systemTheme = matchMedia("(prefers-color-scheme: dark)");
  const bridge = window.ipc;
  const pickerMode = window.settingsMode === "account-picker";
  const startupPage = window.settingsPage === "pending" ? "pending" : undefined;
  const { version, build, arch, running, runningBuild, registrationMismatch } = window.settingsVersion ?? {};
  const wordWrites = new Set([
    "words.add", "words.edit", "words.delete", "words.confirm_temporary", "words.ignore_temporary",
    "words.delete_temporary", "words.clear_temporary",
    "words.set_learning", "words.set_collection", "words.google.confirm",
  ]);
  const requests = new Map();
  let requestId = 0;

  function request(cmd, args = {}, onAnalysing) {
    if (!bridge) return Promise.reject(new Error("无法连接设置宿主。"));
    return new Promise((resolve, reject) => {
      const id = ++requestId;
      requests.set(id, { cmd, resolve, reject, onAnalysing });
      try {
        bridge.postMessage(JSON.stringify({ id, cmd, args }));
      } catch (error) {
        requests.delete(id);
        reject(error);
      }
    });
  }

  window.settingsAnalysing = (id) => requests.get(id)?.onAnalysing?.();

  window.settingsReply = (message) => {
    const pending = requests.get(message?.id);
    if (!pending) return;
    requests.delete(message.id);
    if (!message.ok) {
      pending.reject(new Error(message.error || "宿主请求失败。"));
      return;
    }
    pending.resolve(message.value);
    if (wordWrites.has(pending.cmd)
        && (pending.cmd !== "words.google.confirm" || message.value?.status === "imported")) {
      refresh().catch(showLoadError);
    }
  };

  const pages = {
    general: "常规设置", edit: "输入与纠错", look: "外观与候选窗",
    keys: "快捷键", words: "词库与词频", pending: "临时词库", account: "账号与配置",
  };
  const icons = {
    general: "M3 6h4m4 0h10M3 12h10m4 0h4M3 18h4m4 0h10M7 4v4h4V4zM13 10v4h4v-4zM7 16v4h4v-4z",
    edit: "M14 5l5 5M4 15 16 3a2 2 0 0 1 3 0l2 2a2 2 0 0 1 0 3L9 20l-6 1zM13 21h8",
    look: "M12 2a10 10 0 1 0 0 20c4 0 1-4 2-6 1-2 8 1 8-5 0-5-9-10-9zM7 10h.8M11 6.5h.8M16 8h.8M7.5 15h.8",
    keys: "M4 5h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2M6 9h.1M10 9h.1M14 9h.1M18 9h.1M6 12h.1M10 12h.1M14 12h.1M18 12h.1M8 15.5h8",
    words: "M12 6q-4-3-10-1v14q6-2 10 1 4-3 10-1V5q-6-2-10 1v14",
    pending: "M12 3a9 9 0 1 1-7.8 4.5L2 10m0-5v5h5M12 7v5l4 2",
    account: "M12 12a4.5 4.5 0 1 0 0-9 4.5 4.5 0 0 0 0 9zM4 21a8 7 0 0 1 16 0",
    guide: "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zM16 8l-2.5 5.5L8 16l2.5-5.5z",
    light: "M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10zM12 1v2m0 18v2M1 12h2m18 0h2M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2",
    dark: "M21 14A9.5 9.5 0 1 1 10 3 8 8 0 0 0 21 14z",
    system: "M4 3h16q2 0 2 2v11q0 1-2 1H4q-2 0-2-1V5q0-2 2-2M8 21h8M12 17v4",
    down: "M6 9l6 6 6-6", left: "M14 6l-6 6 6 6", right: "M10 6l6 6-6 6",
    check: "M4 12l5 5L20 6", close: "M6 6l12 12M6 18 18 6",
  };
  const icon = (name, size = 19) => `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8"><path d="${icons[name]}"/></svg>`;
  const logo = `<svg aria-hidden="true" width="34" height="34" viewBox="0 0 36 36"><rect width="36" height="36" rx="10" fill="currentColor"/><path fill="var(--on)" d="M28 7C14 7 12 17 15 22Q17 16 24 11 17 19 17 23C24 23 29 18 28 7M8 13Q7 24 14 25L14 29H17C17 24 13 15 8 13"/></svg>`;
  const themes = { light: "浅色", dark: "深色", system: "跟随系统" };
  const colors = {
    bamboo: "青竹", lake_blue: "湖蓝", indigo: "靛紫",
    rose: "玫瑰", amber: "琥珀", graphite: "石墨",
  };
  const shortcuts = {
    toggle_language: "切换中英文", toggle_punctuation: "切换中英文标点",
    toggle_script: "切换简繁体", toggle_width: "切换半角／全角",
    switch_account: "快速切换账号",
    rare_character: "生僻字模式", symbols: "符号面板", handwriting: "手写匹配",
  };
  const candidateShortcuts = {
    candidate_page_up: { title: "上一页", detail: "显示上一页候选", defaultKey: "PageUp" },
    candidate_page_down: { title: "下一页", detail: "显示下一页候选", defaultKey: "PageDown" },
    dismiss_association: { title: "拒绝联想", detail: "关闭本次联想，保留已输入的文字", defaultKey: "Space" },
  };
  const pagingKeys = ["candidate_page_up", "candidate_page_down"];
  const pagingPresets = {
    page: { label: "PageUp / PageDown（默认）", keys: ["PageUp", "PageDown"] },
    minus: { label: "- / =", keys: ["-", "="] },
    comma: { label: ", / .", keys: [",", "."] },
    arrows: { label: "← / →", keys: ["ArrowLeft", "ArrowRight"] },
  };
  const pagingSingleKeys = new Set(Object.values(pagingPresets).flatMap(({ keys }) => keys));
  const arrowKeyCaps = { ArrowLeft: ["←", "左箭头"], ArrowRight: ["→", "右箭头"] };
  const shortcutTitles = {
    ...shortcuts,
    ...Object.fromEntries(Object.entries(candidateShortcuts).map(([key, { title }]) => [key, title])),
  };
  const defaultShortcuts = {
    toggle_language: "Shift", toggle_punctuation: "Ctrl + .", toggle_script: "Ctrl + Shift + F",
    toggle_width: null, switch_account: "Ctrl + Alt + Q", rare_character: "Ctrl + Alt + R", symbols: "Ctrl + Alt + S", handwriting: null,
    ...Object.fromEntries(Object.entries(candidateShortcuts).map(([key, { defaultKey }]) => [key, defaultKey])),
  };
  const sections = {
    settings: "输入设置与外观", shortcuts: "快捷键",
    user_words: "用户词库与手动词频", learned_frequencies: "自动学习词频",
  };
  const defaultAppearance = { theme: "light", accent: "bamboo", vertical_candidates: false, font_size: 18, candidate_limit: 5 };

  let state;
  let page = "general";
  let busy = false;
  let available = false;
  let readVersion = 0;
  let issue;
  let optimistic;
  let modal;
  let wizard;
  let started = false;
  let toastTimer;

  try {
    const remembered = localStorage.getItem("settings-page");
    if (Object.hasOwn(pages, remembered)) page = remembered;
  } catch {
    // The WebView may use a temporary storage partition.
  }
  if (startupPage) page = startupPage;

  const current = () => state?.accounts.find((account) => account.id === state.current);
  const model = () => optimistic?.id === state.current ? optimistic.data : current().data;
  const esc = (value) => String(value ?? "").replace(/[&<>"']/g,
    (character) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[character]);
  const label = (text) => `aria-label="${esc(text)}" title="${esc(text)}"`;
  const btn = (action, html, classes = "", attributes = "") =>
    `<button type="button" data-action="${esc(action)}" class="${classes}" ${attributes}>${html}</button>`;
  const disabled = (value) => value ? "disabled" : "";
  const pressed = (value) => `aria-pressed="${value}"`;
  const row = (title, detail, control) => `<div class="row"><div><strong>${title}</strong>${detail ? `<p>${detail}</p>` : ""}</div><div class="tools">${control}</div></div>`;
  const group = (title, items) => `<h2>${title}</h2><section class="box">${items}</section>`;
  const field = (id, title, value) => `<label for="${id}">${title}<input id="${id}" type="text" value="${esc(value)}" autocomplete="off" spellcheck="false"></label>`;
  const fieldError = () => `<p id="dialog-error" class="error" role="alert"></p>`;
  const cancel = () => btn("close", "取消");
  const confirm = (title) => btn("submit", title, "primary");
  const segment = (action, entries, selected, title) => `<div class="segment" role="group" aria-label="${title}">${
    entries.map(([value, text]) => btn(action + "/" + value, esc(text), "", pressed(selected === value))).join("")
  }</div>`;
  const toggle = (key, title, detail, isDisabled = false) =>
    `<div class="row"><div><strong>${title}</strong><p>${detail}</p></div>${
      btn(`set/input/${key}/${!model().input[key]}`, "<span></span>", "switch", `role="switch" aria-checked="${model().input[key]}" ${label(title)} ${disabled(isDisabled)}`)
    }</div>`;
  const select = (key, title, values, selected) =>
    `<select data-setting="${key}" aria-label="${title}">${values.map((value) =>
      `<option value="${value}" ${value === selected ? "selected" : ""}>${value}</option>`).join("")}</select>`;

  function paint() {
    const root = document.documentElement;
    const appearance = wizard?.appearance ?? (current() ? model().appearance : defaultAppearance);
    root.classList.toggle("dark", appearance.theme === "dark" || appearance.theme === "system" && systemTheme.matches);
    root.dataset.accent = appearance.accent;
  }
  systemTheme.addEventListener("change", paint);

  function toast(text) {
    clearTimeout(toastTimer);
    $("#toast").textContent = text;
    toastTimer = setTimeout(() => { $("#toast").textContent = ""; }, 2600);
  }

  function applyState(next) {
    if (!Array.isArray(next?.accounts) || !next.accounts.some((item) => item.id === next.current)) {
      throw new Error("设置宿主返回的账号状态无效。");
    }
    if (state?.current !== next.current) {
      resetSample();
      issue = undefined;
      if (modal && !busy) closeDialog();
    }
    state = next;
    available = true;
  }

  async function refresh() {
    const version = ++readVersion;
    let next;
    try {
      next = await request("state");
    } catch (error) {
      if (version !== readVersion) return state;
      throw error;
    }
    if (version !== readVersion) return state;
    if (!available) issue = undefined;
    applyState(next);
    render();
    if (!started) {
      started = true;
      if (next.needs_setup) openWizard(true);
      else if (pickerMode) showPicker();
    }
    return state;
  }

  function showLoadError(error) {
    issue = { text: `读取账号设置失败。${error.message}`, retry: () => refresh().catch(showLoadError) };
    available = false;
    render();
  }

  // One UI-owned write at a time. Forms capture a stable account ID.
  async function run(action, options = {}) {
    if (busy || !available) return;
    const activeModal = modal;
    const activeElement = document.activeElement;
    ++readVersion;
    busy = true;
    issue = undefined;
    setDialogBusy(true, options.progress);
    if (options.preview) {
      optimistic = options.preview;
      render();
    } else if (!activeModal) {
      render();
    }
    let failure;
    let result;
    try {
      result = await action();
    } catch (error) {
      failure = error;
    }
    optimistic = undefined;
    if (!failure && options.sync !== false) {
      try {
        ++readVersion;
        applyState(result);
      } catch (error) {
        issue = { text: `已提交设置。${error.message} 请重新读取账号设置。`, retry: () => refresh().catch(showLoadError) };
        available = false;
      }
    }
    busy = false;
    setDialogBusy(false);
    if (failure) {
      if (activeModal) {
        dialogError(failure.message);
        if (popup.contains(activeElement)) activeElement.focus();
      } else {
        issue = {
          text: `${options.preview ? "保存失败，已还原。" : "操作失败。"}${failure.message}`,
          retry: options.retry,
          paging: options.paging,
        };
      }
    } else {
      options.done?.(result);
    }
    render();
  }

  function update(groupName, key, value, id = state.current) {
    if (!current() || id !== state.current) return;
    const preview = { id, data: { ...current().data, [groupName]: { ...current().data[groupName], [key]: value } } };
    const retry = () => update(groupName, key, value, id);
    return run(() => request(`settings.${groupName}`, { account_id: id, patch: { [key]: value } }), { preview, retry });
  }

  Object.defineProperty(window, "settingsUi", {
    value: Object.freeze({ request, refresh, getState: () => state && structuredClone(state), toast, navigate }),
  });

  function navigate(target, focusHeading = true) {
    if (!Object.hasOwn(pages, target) || busy || wizard) return;
    if (target !== page) {
      page = target;
      resetSample();
    }
    try {
      localStorage.setItem("settings-page", page);
    } catch {
      // Navigation still works without WebView storage.
    }
    render();
    if (focusHeading) ($("#page-title, #dictionary-pane h1") ?? content).focus();
    window.scrollTo(0, 0);
  }

  function renderSidebar() {
    const account = current();
    const count = account?.data.temporary_word_count ?? 0;
    const nav = Object.entries(pages).map(([key, title]) => btn("page/" + key,
      icon(key) + `<span class="label">${title}</span>` +
      (key === "pending" && count ? `<span class="badge" aria-hidden="true">${count}</span>` : ""),
      key === page ? "selected soft" : "soft",
      `${label(key === "pending" && count ? `${title}（${count} 条待确认）` : title)} ${key === page ? 'aria-current="page"' : ""}`,
    )).join("");
    const person = account ? btn("picker",
      `<span class="avatar">${esc([...account.name][0])}</span><span class="label grow"><strong>${esc(account.name)}</strong><small>本地账号</small></span><span class="label">${icon("down", 15)}</span>`,
      "person", `${label(`当前账号：${account.name}，快速切换账号`)} aria-haspopup="dialog" aria-expanded="${modal?.kind === "picker"}"`) : "";
    sidebar.innerHTML = `<div class="brand line">${logo}<span class="label">Ash输入法${
      version ? `<small>发布版本 ${esc(version)}</small>` : ""}</span></div>${person}
      ${account ? `<nav aria-label="设置页面">${nav}</nav><div class="bottom"><hr>${btn("wizard", `${icon("guide")}<span class="label">设置向导</span>`, "guide soft", label("设置向导"))}</div>` : ""}`;
  }

  let dictionaryMount;

  function render() {
    const active = document.activeElement;
    const scope = sidebar.contains(active) ? sidebar : content.contains(active) ? content : null;
    const action = active?.dataset?.action;
    const setting = active?.dataset?.setting;
    const accessible = active?.getAttribute("aria-label");
    paint();
    renderSidebar();
    document.body.classList.toggle("picker-mode", pickerMode);
    const dictionaryPage = !pickerMode && current() && !state.needs_setup && (page === "words" || page === "pending");
    if (dictionaryMount && (!dictionaryPage || dictionaryMount.id !== state?.current || dictionaryMount.page !== page)) {
      dictionaryMount.cleanup();
      dictionaryMount = undefined;
    }
    const alert = issue && !(page === "keys" && issue.paging) ? `<section class="notice" role="alert"><p>${esc(issue.text)}</p>${
      issue.retry ? btn("retry", "重试") : ""}</section>` : "";
    if (!current() || state.needs_setup) {
      content.innerHTML = `<h1 id="page-title" tabindex="-1">Ash输入法设置</h1>${alert}${
        available && state?.needs_setup ? btn("wizard", "开始设置", "primary", disabled(busy)) : ""}`;
    } else if (pickerMode) {
      content.innerHTML = `<h1 id="page-title" tabindex="-1">切换账号</h1>${alert}`;
    } else if (dictionaryPage && !dictionaryMount) {
      content.innerHTML = '<div class="ui-status"></div><section id="dictionary-pane"></section>';
      const pane = $("#dictionary-pane");
      if (typeof window.settingsDictionary?.mount === "function") {
        const cleanup = window.settingsDictionary.mount(pane, { account_id: state.current, page, navigate });
        dictionaryMount = { id: state.current, page, cleanup };
      } else {
        pane.textContent = "词库组件暂未加载。";
      }
    } else if (!dictionaryPage) {
      const resets = { general: "常规设置", edit: "输入与纠错", look: "外观与候选窗", keys: "快捷键" };
      const views = { general: generalPage, edit: inputPage, look: appearancePage, keys: shortcutPage, account: accountPage };
      content.innerHTML = `<header><h1 id="page-title" tabindex="-1">${pages[page]}</h1>${
        resets[page] ? btn("reset", "恢复本页默认值") : page === "account" ? btn("new-account", "新建账号", "primary") : ""
      }</header>${busy && !modal ? '<p role="status" class="notice">正在保存…</p>' : ""}${alert}${
        views[page]()}`;

    }
    if (dictionaryPage) $(".ui-status").innerHTML = alert;
    announcePreview();
    sidebar.inert = !available || state?.needs_setup || pickerMode;
    content.setAttribute("aria-busy", String(busy && !modal));
    if (scope && !popup.open) {
      const replacement = (action && $(`[data-action="${CSS.escape(action)}"]`, scope)) ||
        (setting && $(`[data-setting="${CSS.escape(setting)}"]`, scope)) ||
        (accessible && $(`[aria-label="${CSS.escape(accessible)}"]`, scope));
      if (replacement && !replacement.disabled) replacement.focus({ preventScroll: true });
    }
  }

  function generalPage() {
    const input = model().input;
    const binary = (key, title, left, right) =>
      segment(`set/input/${key}`, [[false, left], [true, right]], !!input[key], title);
    return versionInfo() + group("默认输入状态",
      row("中英文", "同一账号的输入状态在各窗口间共享", binary("english", "默认中英文", "中文", "英文")) +
      row("标点", "可通过快捷键独立切换", binary("western_punctuation", "默认标点", "中文标点", "英文标点")) +
      toggle("punctuation_follows_language", "标点跟随输入模式", "切换中英文输入时，同步切换中英文标点。") +
      row("字形", "中文候选和上屏文字的字形", binary("traditional", "默认字形", "简体", "繁体")) +
      row("字符宽度", "切换半角或全角输入", binary("full_width", "字符宽度", "半角", "全角")) +
      toggle("mode_indicator", "模式提示", "切换语言、标点或字形时显示当前状态。") +
      toggle("show_status_window", "输入状态浮窗", "显示可切换中英文和打开设置的浮窗。")) +
      group("输入工具",
        row("生僻字模式", "按部件查字，例如「火 + 火」显示带拼音的候选。", btn("example/rare", "查看示例")) +
        row("符号面板", "选择中文标点、数学或特殊符号。", btn("example/symbol", "查看示例")));
  }

  function versionInfo() {
    const architecture = arch === "x64" ? "64 位（x64）" : arch === "x86" ? "32 位（x86）" : "未知";
    const detail = (title, value) => `<div><dt>${title}</dt><dd>${esc(value || "未知")}</dd></div>`;
    const versionMismatch = version && running && running !== version;
    const buildMismatch = build && runningBuild && runningBuild !== build;
    return group("版本信息", `<div class="version-info">
      <dl>${detail("设置程序随附版本", version)}${detail("位数", architecture)}${detail("构建号", build)}</dl>
      <dl>${detail("当前使用的输入法版本", running)}${detail("当前使用的构建号", runningBuild)}</dl>
      ${!running && !runningBuild ? "<p>请在要检查的应用中，从输入法浮窗的齿轮打开设置。旧版输入法可能无法报告版本，升级后请完全退出并重新打开该应用。</p>" : ""}
      ${versionMismatch || buildMismatch ? '<p class="version-warning">该应用加载的输入法与设置程序随附的版本或构建号不同。请保存工作，完全退出并重新打开该应用。</p>' : ""}
      ${registrationMismatch ? '<p class="version-warning">Windows 注册的同位数输入法指向另一个目录。</p>' : ""}
    </div>`);
  }

  function inputPage() {
    const input = model().input;
    return group("输入辅助",
      toggle("correction", "拼音纠错", "输入常见的误拼时显示纠错候选。") +
      toggle("associations", "联想", "上屏后显示与刚输入内容相关的候选。") +
      toggle("learning", "自动调频", "根据使用记录调整当前账号的候选排序。")) +
      group("模糊音",
        toggle("fuzzy_enabled", "启用模糊音", "启用后可选择参与匹配的音节分组。") +
        toggle("fuzzy_retroflex", "平翘舌", "z / zh、c / ch、s / sh", !input.fuzzy_enabled) +
        toggle("fuzzy_n_l", "鼻边音", "n / l", !input.fuzzy_enabled) +
        toggle("fuzzy_nasal_finals", "前后鼻音", "an / ang、en / eng、in / ing", !input.fuzzy_enabled)) +
      group("用户词库", row("管理词条", "搜索、添加词语和调整手动词频。", btn("page/words", "打开词库")));
  }

  const scenes = { pinyin: "拼音", rare: "生僻字", symbol: "符号", association: "联想" };
  const samples = {
    pinyin: ["chun'feng", "春风 春峰 淳风 春丰 春凤 纯风 春枫 春锋 春封 纯峰".split(" ")],
    rare: ["火 + 火", ["炎 yán", "焱 yàn", "燚 yì", "燊 shēn"]],
    association: ["联想 · 春风", ["拂面", "又绿", "十里", "化雨", "得意", "如沐", "吹", "里"]],
  };
  const symbolSamples = {
    common: ["常用", ["。", "，", "、", "！", "？", "……", "——", "“”", "《》", "；"]],
    punctuation: ["中文标点", ["，", "。", "、", "；", "：", "？", "！", "“”", "‘’", "《》", "（）", "……", "——"]],
    math: ["数学", ["±", "×", "÷", "≠", "≈", "≤", "≥", "∞", "√", "∑"]],
    special: ["特殊符号", ["★", "☆", "●", "◆", "→", "℃", "￥", "®", "©", "✓"]],
  };
  const landscape = `<svg class="land" viewBox="0 0 900 222" preserveAspectRatio="xMidYMax slice" aria-hidden="true">
    <circle cx="118" cy="93" r="22" fill="#edb36d" opacity=".48"/>
    <path d="M0 131L44 112 57 114 86 99 110 115 118 113 162 137 219 105 301 151 580 140 680 121 720 134 786 100 798 102 834 79 849 91 857 89 900 122V222H0" fill="currentColor" opacity=".09"/>
    <path d="M0 90L36 119 54 120 114 153 136 148 175 162 250 155 351 195 590 188 700 155 717 158 810 116 824 120 865 98 900 87V222H0" fill="currentColor" opacity=".13"/>
    <path d="M0 159Q86 175 111 196T231 222H0M900 161Q839 196 681 222H900" fill="currentColor" opacity=".17"/>
    <path d="M149 81q6 0 9 4 2-6 8-7M173 69q5 0 7 3 1-4 6-5M195 78q3 0 5 2 2-3 5-3" fill="none" stroke="currentColor" stroke-linecap="round" opacity=".5"/></svg>`;
  let scene = "pinyin";
  let candidateIndex = 0;
  let symbolCategory = "common";
  let previewModes = {};

  function resetSample(next = "pinyin") {
    scene = next;
    candidateIndex = 0;
    symbolCategory = "common";
    previewModes = {};
  }

  function sample() {
    return scene === "symbol" ? symbolSamples[symbolCategory] : samples[scene];
  }

  const previewInput = () => ({ ...model().input, ...previewModes });

  function sampleText(text, input) {
    return input.traditional ? text.replace(/[风凤纯枫锋绿丰]/g,
      (character) => ({ 风: "風", 凤: "鳳", 纯: "純", 枫: "楓", 锋: "鋒", 绿: "綠", 丰: "豐" })[character]) : text;
  }

  function announcePreview() {
    const region = $("#preview-status");
    const previewVisible = !pickerMode && current() && !state.needs_setup && page === "look";
    let text = "";
    if (previewVisible) {
      const count = model().appearance.candidate_limit;
      const pageIndex = Math.floor(candidateIndex / count);
      const firstWord = sampleText(sample()[1][pageIndex * count], previewInput()).replace(" ", "，");
      text = `第 ${pageIndex + 1} 页，首项 ${firstWord}`;
    }
    if (region.textContent !== text) region.textContent = text;
  }

  function candidate(appearance, input, interactive = true) {
    const [rawCode, rawWords] = interactive ? sample() : samples.pinyin;
    const count = appearance.candidate_limit;
    const highlighted = interactive ? candidateIndex : 0;
    const start = Math.floor(highlighted / count) * count;
    const modeButtons = [
      ["english", input.english ? "英" : "中", "切换中英文"],
      ["western_punctuation", input.western_punctuation ? ". ," : "。，", "切换标点"],
      ["traditional", input.traditional ? "繁" : "简", "切换简繁体"],
    ].map(([key, text, title]) => btn(`preview-mode/${key}`, text, "soft", label(`预览${title}（当前 ${text}）`))).join("");
    return `<div class="candidate" style="--candidate-size:${appearance.font_size}px">
      <div class="code"><span class="pinyin">${esc(sampleText(rawCode, input))}</span><div class="candidate-modes">${modeButtons}</div></div>
      <div class="options ${appearance.vertical_candidates ? "vertical" : ""}" role="group" aria-label="候选项">${rawWords.slice(start, start + count).map((word, index) => {
        const [text, reading] = sampleText(word, input).split(" ");
        return btn(`candidate/${start + index}`, `<small>${index + 1}</small><span>${esc(text)}</span>${reading ? `<span class="reading">${esc(reading)}</span>` : ""}`,
          "", `${pressed(highlighted === start + index)} ${label(`第 ${index + 1} 项，${text}${reading ? `，${reading}` : ""}`)}`);
      }).join("")}</div>
      <div class="preview-pager"><small>第 ${start / count + 1} / ${Math.ceil(rawWords.length / count)} 页</small>
        ${btn("preview-prev", icon("left", 16), "soft", `${label("上一页候选")} ${disabled(start === 0)}`)}
        ${btn("preview-next", icon("right", 16), "soft", `${label("下一页候选")} ${disabled(start + count >= rawWords.length)}`)}</div>
    </div>`;
  }

  function themeSelectors(appearance, prefix) {
    const cards = Object.entries(themes).map(([key, title]) => btn(`${prefix}/theme/${key}`,
      `<span class="mini ${key}">${key !== "dark" ? "<i></i>" : ""}${key !== "light" ? '<i class="night"></i>' : ""}</span>
      <span class="spread"><span class="line">${icon(key, 17)}${title}</span><span class="check">${icon("check", 14)}</span></span>`,
      "theme", pressed(appearance.theme === key))).join("");
    const swatches = Object.entries(colors).map(([key, title]) => btn(`${prefix}/accent/${key}`,
      icon("check", 16), "swatch", `data-swatch="${key}" ${label(title)} ${pressed(appearance.accent === key)}`)).join("");
    return `<h2>主题模式</h2><div class="themes">${cards}</div>` +
      group("皮肤配色", row(`主题色 <span class="muted">${colors[appearance.accent]}</span>`, "",
        `<div class="swatches" role="group" aria-label="皮肤配色">${swatches}</div>`));
  }

  function appearancePage() {
    const { appearance } = model();
    return `<section class="stage" aria-label="候选窗预览">${landscape}<div class="spread">
      <strong class="preview-label">实时预览</strong>${segment("scene", Object.entries(scenes), scene, "预览类型")}</div>
      ${scene === "symbol" ? `<div class="symbol-categories">${segment("symbol-category",
        Object.entries(symbolSamples).map(([key, [name]]) => [key, name]), symbolCategory, "符号分类")}</div>` : ""}
      <div class="display">${candidate(appearance, previewInput())}</div></section>` +
      themeSelectors(appearance, "set/appearance") +
      group("候选窗设置", row("排列方式", "",
        segment("set/appearance/vertical_candidates", [[false, "横排"], [true, "竖排"]], appearance.vertical_candidates, "排列方式")) +
        row("每页候选数", "", select("candidate_limit", "每页候选数", [3, 4, 5, 6, 7, 8, 9], appearance.candidate_limit)) +
        row("候选字号", "", select("font_size", "候选字号", [16, 18, 20, 22, 24], appearance.font_size)));
  }

  const shortcutBinding = (data, key) => Object.hasOwn(data.shortcuts, key)
    ? data.shortcuts[key] : defaultShortcuts[key];
  const shortcutKeyLabel = (binding) => arrowKeyCaps[binding]?.[1] ?? (binding === "Space" ? "空格" : binding);
  const keyCaps = (binding) => binding
    ? binding.split(" + ").map((key) => {
      const arrow = arrowKeyCaps[key];
      return arrow ? `<kbd role="img" aria-label="${arrow[1]}">${arrow[0]}</kbd>` : `<kbd>${esc(shortcutKeyLabel(key))}</kbd>`;
    }).join("<span>+</span>")
    : '<span class="muted">未设置</span>';
  const pagingPreset = (data) => Object.entries(pagingPresets).find(([, { keys }]) =>
    pagingKeys.every((key, index) => shortcutBinding(data, key) === keys[index]))?.[0] ?? "custom";

  function pagingPresetRow(data) {
    const selected = pagingPreset(data);
    return `<div class="row paging-preset">
      <div><label for="paging-preset"><strong>翻页键方案</strong></label></div>
      <div class="tools"><div class="paging-field">
        <select id="paging-preset" data-setting="paging_preset" aria-describedby="paging-hint paging-error" ${disabled(busy)}>
          ${Object.entries(pagingPresets).map(([value, preset]) =>
            `<option value="${value}" ${value === selected ? "selected" : ""}>${preset.label}</option>`).join("")}
          <option value="custom" ${selected === "custom" ? "selected" : ""}>自定义</option>
        </select>
        <p id="paging-hint">在首页按上一页或在末页按下一页时，保留当前候选，不输入字符。</p>
        ${selected === "custom" ? btn("edit-paging", "编辑自定义翻页键", "flat", disabled(busy)) : ""}
      </div></div>
    </div>`;
  }

  function shortcutPage() {
    const data = model();
    const shortcutRow = (key, title, detail = "") =>
      row(title, detail, `<span class="binding">${keyCaps(shortcutBinding(data, key))}</span>${btn("record/" + key, "编辑", "", `${label(`编辑${title}快捷键`)} ${disabled(busy)}`)}`);
    const candidateRows = Object.entries(candidateShortcuts).map(([key, { title, detail }]) =>
      shortcutRow(key, title, key === "dismiss_association" && !data.input.associations
        ? `${detail}。开启联想后生效` : detail)).join("");
    return group("自定义快捷键", Object.entries(shortcuts).map(([key, title]) => shortcutRow(key, title)).join("")) +
      group("候选窗快捷键", `<div class="candidate-shortcuts">${pagingPresetRow(data)}${candidateRows}</div>`) +
      `<p id="paging-error" class="error" role="alert">${issue?.paging ? esc(issue.text) : ""}</p>`;
  }

  async function savePagingPreset(value) {
    const { keys } = pagingPresets[value];
    const { id, data } = current();
    const patch = Object.fromEntries(pagingKeys.map((key, index) => [key, keys[index]]));
    const preview = { id, data: { ...data, shortcuts: { ...data.shortcuts, ...patch } } };
    await run(() => request("settings.shortcuts", { account_id: id, patch }), {
      preview, paging: true, done: () => toast("快捷键已保存。"),
    });
    if (page === "keys" && state.current === id && document.activeElement === document.body) {
      $("#paging-preset")?.focus({ preventScroll: true });
    }
  }

  function accountPage() {
    return group("本地账号", state.accounts.map((account) => {
      const active = account.id === state.current;
      const status = [active ? "当前账号" : "", account.id === state.default ? "默认账号" : ""].filter(Boolean).join(" · ");
      return row(esc(account.name), status, `${btn(`switch/${account.id}`, "切换", "", disabled(active))}
        ${btn(`rename/${account.id}`, "改名", "", label(`改名 ${account.name}`))}
        ${btn(`delete/${account.id}`, "删除", "danger", `${label(`删除 ${account.name}`)} ${disabled(active || account.id === state.default)}`)}`);
    }).join("") + row("管理默认账号", "要删除某个账号，请先切换当前账号并将其他账号设为默认。",
      btn(`default/${state.current}`, "将当前账号设为默认", "", disabled(state.current === state.default)))) +
      group("配置迁移",
        row("导出配置", "选择要导出的设置、快捷键或词库。", btn("export", "导出配置")) +
        row("导入配置", "预览配置包，然后创建新的本地账号。", btn("import", "导入配置")));
  }

  function showDialog(kind, title, body, footer, focus, extra = "") {
    if (!popup.open) modal = { opener: document.activeElement };
    modal.kind = kind;
    popup.className = extra;
    popup.innerHTML = `<header class="spread"><h2 id="dialog-title" tabindex="-1">${title}</h2>${
      btn("close", icon("close", 17), "flat", label("关闭"))}</header>
      <div class="dialog-body">${body}</div>${fieldError()}<p id="dialog-progress" role="status" hidden>正在处理…</p>
      <footer>${footer}</footer>`;
    if (!popup.open) popup.showModal();
    $(focus || "#dialog-title", popup)?.focus();
  }

  function closeDialog() {
    const opener = modal?.opener;
    if (modal?.configPreviewId) {
      request("config.cancel", { preview_id: modal.configPreviewId }).catch(() => {});
    }
    const action = opener?.dataset?.action;
    if (popup.open) popup.close();
    modal = undefined;
    wizard = undefined;
    paint();
    $(`[data-action="picker"]`)?.setAttribute("aria-expanded", "false");
    if (opener?.isConnected) opener.focus();
    else if (action) $(`[data-action="${CSS.escape(action)}"]`)?.focus();
  }

  function dismiss() {
    if (pickerMode && modal?.kind === "picker") {
      bridge?.postMessage(JSON.stringify({ id: ++requestId, cmd: "picker.close", args: {} }));
    }
    closeDialog();
  }

  function dialogError(message = "") {
    const error = $("#dialog-error", popup);
    if (error) error.textContent = message;
  }

  function setDialogBusy(saving, message = "正在处理…") {
    if (!popup.open) return;
    popup.setAttribute("aria-busy", String(saving));
    const progress = $("#dialog-progress", popup);
    if (saving) progress.textContent = message;
    progress.hidden = !saving;
    if (saving) {
      modal.lockedControls = [...popup.querySelectorAll("button:enabled, input:enabled")];
      modal.lockedControls.forEach((control) => { control.disabled = true; });
    } else {
      modal.lockedControls?.forEach((control) => { control.disabled = false; });
      modal.lockedControls = undefined;
    }
  }

  popup.addEventListener("cancel", (event) => {
    event.preventDefault();
    if (!busy && modal) dismiss();
  });
  popup.addEventListener("keyup", (event) => {
    if (event.key === " " && modal?.recordedSpace) {
      event.preventDefault();
      modal.recordedSpace = false;
    }
  });

  function validateName(name, except) {
    if (![...name].length || [...name].length > 16 || /[\u0000-\u001f\u007f-\u009f]/u.test(name)) {
      dialogError("账号名称须为 1–16 个字符。");
      $("#account-name")?.focus();
      return false;
    }
    const compare = (text) => text.toLowerCase();
    if (state.accounts.some((account) => account.id !== except && compare(account.name) === compare(name))) {
      dialogError("该账号名称已存在。");
      $("#account-name")?.focus();
      return false;
    }
    return true;
  }

  function openName(account) {
    showDialog("name", account ? "改名" : "新建账号", field("account-name", "账号名称", account?.name),
      cancel() + confirm("保存"), "#account-name");
    modal.submit = () => {
      const name = $("#account-name").value.trim();
      if (!validateName(name, account?.id)) return;
      const cmd = account ? "account.rename" : "account.create";
      const args = account ? { account_id: account.id, name } : { name };
      run(() => request(cmd, args), { done: () => { closeDialog(); toast("账号已保存。"); } });
    };
  }

  function openDelete(account) {
    showDialog("delete", "删除账号", `<p>确定删除「${esc(account.name)}」及其本地设置、词库和词频？</p>`,
      cancel() + btn("submit", "删除", "danger"), '[data-action="close"].flat');
    modal.submit = () => run(() => request("account.delete", { account_id: account.id }), {
      done: () => { closeDialog(); toast("账号已删除。"); },
    });
  }

  function showPicker() {
    const options = state.accounts.map((account) => {
      const active = account.id === state.current;
      return btn(`switch/${account.id}`,
        `<span class="grow">${esc(account.name)}</span>${active ? icon("check", 16) : ""}`,
        "pick", `${label(account.name + (active ? "，当前账号" : ""))} ${active ? 'aria-current="true"' : ""}`);
    }).join("");
    showDialog("picker", "切换账号", `<div class="picker-options" role="group" aria-label="本地账号">${options}</div>`,
      pickerMode ? btn("close", "取消") : btn("manage", "管理账号"), '[aria-current="true"]', "picker");
    const anchor = $('[data-action="picker"]');
    if (anchor) {
      const rect = anchor.getBoundingClientRect();
      popup.style.setProperty("--picker-left", `${Math.max(8, Math.min(rect.left, innerWidth - 268))}px`);
      popup.style.setProperty("--picker-top", `${Math.max(8, Math.min(rect.bottom + 6, innerHeight - popup.offsetHeight - 8))}px`);
      anchor.setAttribute("aria-expanded", "true");
    }
  }

  function switchAccount(id) {
    if (busy) return;
    if (id === state.current) {
      if (modal?.kind === "picker") {
        dismiss();
        render();
      }
      return;
    }
    if (modal?.kind === "record") closeDialog();
    return run(() => request("account.switch", { account_id: id }), {
      retry: () => switchAccount(id),
      done: () => {
        if (modal?.kind === "picker") closeDialog();
        toast(`已切换账号。`);
      },
    });
  }

  function openShortcut(key, pair = false) {
    const account = current();
    const title = shortcutTitles[key];
    const isCandidate = Object.hasOwn(candidateShortcuts, key);
    const standalone = key === "dismiss_association" ? "空格" : isCandidate
      ? "PageUp、PageDown、-、=、,、.、左箭头或右箭头" : "Shift";
    const allowed = `${standalone}，或 Ctrl / Alt 加字母、数字或句点（可附带 Shift）`;
    const keys = pair ? pagingKeys : [key];
    const patch = Object.fromEntries(keys.map((name) => [name, shortcutBinding(account.data, name)]));
    const controls = keys.map((name, index) => {
      const suffix = index ? "-down" : "";
      const caption = pair ? shortcutTitles[name] : "";
      return `<div class="record-controls">${caption}
        <button type="button" class="shortcut-capture" id="capture${suffix}" aria-label="录制${caption}快捷键" aria-describedby="recorded-binding${suffix} record-hint dialog-error"><span id="recorded-binding${suffix}" class="binding" aria-live="polite"></span></button>
        ${btn("clear-binding" + (pair ? "/" + name : ""), "清除", "flat", label("清除" + caption))}
      </div>`;
    });
    showDialog("record", pair ? "自定义翻页快捷键" : `编辑${title}快捷键`, `<p>当前账号：${esc(account.name)}</p>
      <p id="record-hint">可录入${allowed}。${isCandidate ? "" : "单独的 Shift 在松开时录入。"}</p>
      ${controls.join("")}`, cancel() + confirm("保存"), "#capture");
    const save = $('[data-action="submit"]', popup);
    const captures = popup.querySelectorAll(".shortcut-capture");
    function preview(message = "") {
      keys.forEach((name, index) => {
        $("span", captures[index]).innerHTML = keyCaps(patch[name]);
        const binding = patch[name];
        const conflict = binding && Object.keys(shortcutTitles).find((other) => other !== name &&
          (Object.hasOwn(patch, other) ? patch[other] : shortcutBinding(current().data, other)) === binding);
        if (conflict && !message) message = `${shortcutKeyLabel(binding)} 已用于『${shortcutTitles[conflict]}』，请更换按键。`;
      });
      dialogError(message);
      save.disabled = Boolean(message);
    }
    function chord(event) {
      if (/^Key[A-Z]$/.test(event.code)) return event.code.slice(3);
      if (/^Digit[0-9]$/.test(event.code)) return event.code.slice(5);
      return event.code === "Period" ? "." : null;
    }
    captures.forEach((capture, index) => {
      const key = keys[index];
      const title = shortcutTitles[key];
      let shiftAlone = false;
      capture.addEventListener("keydown", (event) => {
        if (event.key === "Tab" || event.key === "Escape" || busy) return;
        event.preventDefault();
        if (event.key === " ") modal.recordedSpace = true;
        if (event.repeat) return;
        const unmodified = !(event.ctrlKey || event.altKey || event.shiftKey || event.metaKey);
        if (event.key === "Shift" && !event.ctrlKey && !event.altKey && !event.metaKey) {
          shiftAlone = true;
          return;
        }
        shiftAlone = false;
        if (event.metaKey || event.key === "Meta" ||
            (event.altKey && [" ", "F4"].includes(event.key)) ||
            (event.ctrlKey && event.altKey && event.key === "Delete")) {
          preview("此按键或组合由系统保留，请更换按键。");
          return;
        }
        if (["Control", "Alt", "Shift"].includes(event.key)) return;
        const altGraph = event.getModifierState("AltGraph");
        if (isCandidate && unmodified && !altGraph && !event.isComposing && !event.code.startsWith("Numpad") &&
            (key === "dismiss_association" ? event.key === " " : pagingSingleKeys.has(event.key))) {
          patch[key] = event.key === " " ? "Space" : event.key;
          preview();
          return;
        }
        const final = chord(event);
        if (!final || altGraph || event.key === "Dead" || event.isComposing || !(event.ctrlKey || event.altKey)) {
          preview(`此键无法用于${title}，请使用${allowed}。`);
          return;
        }
        patch[key] = [event.ctrlKey && "Ctrl", event.altKey && "Alt", event.shiftKey && "Shift", final].filter(Boolean).join(" + ");
        preview();
      });
      capture.addEventListener("keyup", (event) => {
        if (event.key !== "Shift" || !shiftAlone || busy) return;
        shiftAlone = false;
        event.preventDefault();
        if (isCandidate) {
          preview(`此键无法用于${title}，请使用${allowed}。`);
          return;
        }
        patch[key] = "Shift";
        preview();
      });
      capture.addEventListener("blur", () => { shiftAlone = false; });
    });
    modal.clear = (name = key) => {
      patch[name] = null;
      preview();
      captures[keys.indexOf(name)].focus();
    };
    modal.submit = () => {
      if (save.disabled || state.current !== account.id) return;
      dialogError();
      run(() => request("settings.shortcuts", { account_id: account.id, patch }), {
        progress: "正在保存…",
        done: () => { closeDialog(); toast("快捷键已保存。"); },
      });
    };
    preview();
  }

  function openReset() {
    const account = current();
    const target = page;
    const reset = {
      general: ["input", { english: false, western_punctuation: false, punctuation_follows_language: true, traditional: false, full_width: false, mode_indicator: true, show_status_window: true }],
      edit: ["input", { correction: false, associations: true, learning: true, fuzzy_enabled: false, fuzzy_retroflex: true, fuzzy_n_l: false, fuzzy_nasal_finals: false }],
      look: ["appearance", defaultAppearance],
      keys: ["shortcuts", defaultShortcuts],
    }[target];
    if (!reset) return;
    const [groupName, patch] = reset;
    const summary = target === "keys"
      ? `将『${esc(account.name)}』的 ${Object.keys(defaultShortcuts).length} 项快捷键恢复为默认值？`
      : `将「${esc(account.name)}」的「${pages[target]}」恢复为默认值？`;
    showDialog("reset", "恢复本页默认值", `<p>${summary}</p>`, cancel() + confirm("恢复默认"));
    modal.submit = () => run(() => request(`settings.${groupName}`, { account_id: account.id, patch }), {
      progress: "正在保存…",
      done: () => { closeDialog(); toast("本页已恢复默认值。"); },
    });
  }

  function openExport() {
    const account = current();
    const checks = Object.entries(sections).map(([key, text]) => `<label class="choice">
      <input type="checkbox" name="${key}" ${key !== "learned_frequencies" ? "checked" : ""}>${text}</label>`).join("");
    showDialog("export", "导出配置", `<p>来源账号「${esc(account.name)}」。导出文件使用明文，包含所选内容。临时词及未上屏内容留在本机。</p>${checks}`,
      cancel() + confirm("导出"));
    modal.submit = () => {
      const selected = Object.fromEntries([...popup.querySelectorAll("input")].map((input) => [input.name, input.checked]));
      if (!Object.values(selected).some(Boolean)) {
        dialogError("请至少选择一项。");
        return;
      }
      run(() => request("config.export", { account_id: account.id, sections: selected }), {
        sync: false, progress: "正在导出配置…",
        done: (path) => {
          if (!path) return;
          closeDialog();
          toast("配置已导出。");
        },
      });
    };
  }

  function openImport() {
    showDialog("import", "导入配置", `<p>选择配置包，查看其中的设置、快捷键和词条。</p>`,
      cancel() + btn("choose-file", "选择配置文件", "primary"));
    modal.configPreviewId = undefined;
    modal.submit = undefined;
  }

  function chooseImport() {
    run(async () => {
      const path = await request("file.open", { kind: "config" });
      if (!path) return null;
      try {
        const summary = await request("config.preview", { path });
        return { path, summary };
      } catch (error) {
        // The host has released the previous preview after another file was selected.
        openImport();
        throw error;
      }
    }, {
      sync: false, progress: "正在读取配置…",
      done: (preview) => {
        if (preview) showImportPreview(preview);
      },
    });
  }

  function showImportPreview({ path, summary }) {
    const included = Object.entries(sections).filter(([key]) => summary.sections[key]).map(([, text]) => `<li>${text}</li>`).join("");
    const name = [...`${summary.source_name}（导入）`].slice(0, 16).join("");
    showDialog("import", "预览配置", `<p class="filename">${esc(path.split(/[\\/]/).pop())}</p>
      <dl class="summary"><div><dt>来源账号</dt><dd>${esc(summary.source_name)}</dd></div>
      <div><dt>用户词条</dt><dd>${esc(summary.user_word_count)} 条</dd></div></dl>
      <ul class="muted">${included}</ul>${field("account-name", "新账号名称", name)}`,
      cancel() + btn("choose-file", "更换文件") + confirm("创建并切换"), "#account-name");
    modal.configPreviewId = summary.preview_id;
    modal.submit = () => {
      const name = $("#account-name").value.trim();
      if (!validateName(name)) return;
      run(() => request("config.import", { preview_id: summary.preview_id, name }), {
        progress: "正在导入配置…",
        done: () => {
          modal.configPreviewId = undefined;
          closeDialog();
          toast("配置已导入并切换账号。");
        },
      });
    };
  }

  const wizardTitles = ["欢迎", "输入习惯", "外观", "确认设置"];

  function openWizard(first = false) {
    const account = current();
    if (!account) return;
    wizard = {
      first, step: 0, id: account.id, name: account.name,
      input: { ...account.data.input }, appearance: { ...account.data.appearance },
      originalInput: account.data.input, originalAppearance: account.data.appearance,
    };
    if (first) wizard.input.collect_temporary_words = false;
    drawWizard();
  }

  function drawWizard() {
    const { step, first, name, input, appearance } = wizard;
    const progress = `<p class="step-count">第 ${step + 1} / 4 步</p>`;
    let body;
    let focus;
    if (step === 0) {
      body = `<p>每个本地账号分别保存输入设置、快捷键、词库和词频。</p>${field("account-name", "账号名称", name)}`;
      focus = "#account-name";
    } else if (step === 1) {
      body = `<div class="box">${row("默认语言", input.punctuation_follows_language ? "初始标点随语言设置，之后可独立切换。" : "更改语言时保留当前标点设置。",
        segment("draft/english", [[false, "中文"], [true, "英文"]], input.english, "默认语言"))}
        ${row("默认字形", "", segment("draft/traditional", [[false, "简体"], [true, "繁体"]], input.traditional, "默认字形"))}
        ${row("收集临时词", "临时词经你确认后才加入用户词库。", btn(`draft/collect_temporary_words/${!input.collect_temporary_words}`,
          "<span></span>", "switch", `aria-label="收集临时词" role="switch" aria-checked="${input.collect_temporary_words}"`))}</div>`;
    } else if (step === 2) {
      body = `<div class="wizard-preview" inert>${candidate(appearance, input, false)}</div>${themeSelectors(appearance, "draft-look")}`;
    } else {
      body = `<dl class="summary">
        <div><dt>账号</dt><dd>${esc(name)}</dd></div>
        <div><dt>默认语言</dt><dd>${input.english ? "英文" : "中文"}</dd></div>
        <div><dt>字形</dt><dd>${input.traditional ? "繁体" : "简体"}</dd></div>
        <div><dt>收集临时词</dt><dd>${input.collect_temporary_words ? "开启" : "关闭"}</dd></div>
        <div><dt>外观</dt><dd>${themes[appearance.theme]} · ${colors[appearance.accent]}</dd></div>
      </dl>`;
    }
    const footer = `${step > 0 ? btn("wizard-back", "上一步") : ""}${
      first ? btn("wizard-skip", "暂不设置", "soft") : cancel()}${
      step < 3 ? btn("wizard-next", "下一步", "primary") : confirm("完成")}`;
    showDialog("wizard", wizardTitles[step], progress + body, footer, focus, "wizard");
    modal.submit = () => finishWizard(false);
    paint();
  }

  function stepWizard(delta) {
    if (wizard.step === 0) {
      wizard.name = $("#account-name").value.trim();
      if (delta > 0 && !validateName(wizard.name, wizard.id)) return;
    }
    wizard.step += delta;
    drawWizard();
  }

  function changedFields(value, original) {
    return Object.fromEntries(Object.entries(value).filter(([key, entry]) => original[key] !== entry));
  }

  function finishWizard(skip) {
    const { first, id, name, input, appearance, originalInput, originalAppearance } = wizard;
    const args = skip ? { account_id: id } : {
      account_id: id, name, input: changedFields(input, originalInput),
      appearance: changedFields(appearance, originalAppearance),
    };
    run(() => request(skip ? "wizard.skip" : "wizard.finish", args), {
      done: () => {
        if (!available) {
          closeDialog();
          return;
        }
        if (first) {
          closeDialog();
          navigate(startupPage ?? "general");
        }
        if (skip) return;
        wizard = undefined;
        showDialog("complete", "设置已完成",
          `<p>按 <kbd>Win</kbd> + <kbd>空格</kbd> 切换到 Ash输入法。</p><p>可在候选窗预览中试用拼音、符号、生僻字和联想。</p>`,
          btn("close", "关闭") + btn("try-preview", "试打预览", "primary"));
      },
    });
  }

  function setDraft(groupName, key, value, focusOn) {
    const target = wizard[groupName];
    const parsed = typeof target[key] === "boolean" ? value === "true" : value;
    if (key === "english" && target.punctuation_follows_language && target.english !== parsed) target.western_punctuation = parsed;
    target[key] = parsed;
    drawWizard();
    const action = key === "collect_temporary_words" ? `draft/${key}/${!parsed}` : focusOn;
    $(`[data-action="${CSS.escape(action)}"]`, popup)?.focus({ preventScroll: true });
  }

  function stepCandidates(amount, byPage = false) {
    const count = model().appearance.candidate_limit;
    const length = sample()[1].length;
    const index = byPage ? (Math.floor(candidateIndex / count) + amount) * count : candidateIndex + amount;
    if (index < 0 || index >= length) return;
    candidateIndex = index;
    render();
    $(`[data-action="candidate/${candidateIndex}"]`, content)?.focus({ preventScroll: true });
  }

  function dispatch(action) {
    if (busy || !available && action !== "retry" && action !== "close") return;
    const [cmd, key, value, settingValue] = action.split("/");
    const account = state?.accounts.find(({ id }) => id === key);
    switch (cmd) {
      case "page": navigate(key); break;
      case "manage": closeDialog(); navigate("account"); break;
      case "picker": showPicker(); break;
      case "new-account": openName(); break;
      case "rename": openName(account); break;
      case "delete": openDelete(account); break;
      case "switch": switchAccount(key); break;
      case "default": run(() => request("account.default", { account_id: key }), {
        retry: () => dispatch(action), done: () => toast("默认账号已更新。"),
      }); break;
      case "set": update(key, value, settingValue === "true" ? true : settingValue === "false" ? false : settingValue); break;
      case "reset": openReset(); break;
      case "record": openShortcut(key); break;
      case "edit-paging": openShortcut(pagingKeys[0], true); break;
      case "clear-binding": modal?.clear(key); break;
      case "export": openExport(); break;
      case "import": openImport(); break;
      case "choose-file": chooseImport(); break;
      case "wizard": openWizard(state.needs_setup); break;
      case "wizard-back": stepWizard(-1); break;
      case "wizard-next": stepWizard(1); break;
      case "wizard-skip": finishWizard(true); break;
      case "draft": setDraft("input", key, value, action); break;
      case "draft-look": setDraft("appearance", key, value, action); break;
      case "try-preview":
        closeDialog();
        resetSample();
        navigate("look", false);
        $('[data-action="candidate/0"]', content)?.focus();
        break;
      case "example": navigate("look"); resetSample(key); render(); break;
      case "scene": resetSample(key); render(); break;
      case "symbol-category":
        symbolCategory = key;
        candidateIndex = 0;
        render();
        break;
      case "preview-mode": {
        const input = model().input;
        previewModes[key] = !(previewModes[key] ?? input[key]);
        if (key === "english" && input.punctuation_follows_language) {
          previewModes.western_punctuation = previewModes.english;
        }
        render();
        break;
      }
      case "preview-prev": if (!wizard) stepCandidates(-1, true); break;
      case "preview-next": if (!wizard) stepCandidates(1, true); break;
      case "candidate": {
        if (wizard) break;
        candidateIndex = Number(key);
        toast(`预览选中「${sampleText(sample()[1][candidateIndex], previewInput())}」`);
        render();
        break;
      }
      case "submit": modal?.submit?.(); break;
      case "close": dismiss(); render(); break;
      case "retry": issue?.retry?.(); break;
    }
  }

  document.addEventListener("click", (event) => {
    const control = event.target.closest("button[data-action]");
    if (control && !control.closest("#dictionary-pane")) dispatch(control.dataset.action);
  });

  content.addEventListener("change", (event) => {
    const setting = event.target.dataset.setting;
    if (setting === "paging_preset") {
      const value = event.target.value;
      if (value === "custom" && !busy && available && !popup.open) {
        event.target.value = pagingPreset(model());
        openShortcut(pagingKeys[0], true);
      } else if (busy || !available || popup.open || !Object.hasOwn(pagingPresets, value)) {
        event.target.value = pagingPreset(model());
      } else {
        savePagingPreset(value);
      }
      return;
    }
    if (["font_size", "candidate_limit"].includes(setting)) {
      if (busy) event.target.value = model().appearance[setting];
      else update("appearance", setting, Number(event.target.value));
    }
  });

  document.addEventListener("keydown", (event) => {
    if (busy || event.defaultPrevented) return;
    const target = event.target;
    if (popup.open && event.key === "Tab") {
      const controls = [...popup.querySelectorAll("button:enabled, input:enabled")];
      const start = controls[0];
      const end = controls.at(-1);
      if (event.shiftKey && target === start || !event.shiftKey && target === end) {
        event.preventDefault();
        (event.shiftKey ? end : start)?.focus();
      }
      return;
    }
    if (modal?.kind === "picker") {
      const options = [...popup.querySelectorAll(".picker-options button")];
      const index = options.indexOf(target);
      const arrow = { ArrowDown: 1, ArrowUp: -1 }[event.key];
      if (arrow) {
        event.preventDefault();
        const next = index < 0 ? (arrow > 0 ? 0 : options.length - 1) : (index + arrow + options.length) % options.length;
        options[next]?.focus();
      } else if (/^[1-9]$/.test(event.key)) {
        event.preventDefault();
        options[Number(event.key) - 1]?.focus();
      }
    } else if (modal && event.key === "Enter" && target.matches("#account-name")) {
      event.preventDefault();
      if (wizard?.step === 0) stepWizard(1);
      else modal.submit?.();
    } else if (!modal && target.closest(".candidate")) {
      const offset = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1, PageDown: 1, PageUp: -1 }[event.key];
      if (offset) {
        event.preventDefault();
        stepCandidates(offset, event.key.startsWith("Page"));
      }
    }
  });

  refresh().catch(showLoadError);
})();
