const assert = require("node:assert/strict");
const { existsSync } = require("node:fs");
const { chromium } = require("playwright-core");
const { pathToFileURL } = require("node:url");
const path = require("node:path");

const url = pathToFileURL(path.join(__dirname, "index.html")).href;
const browserCandidates = [
  process.env.BROWSER_EXE,
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
].filter(Boolean);
const input = {
  english: false, western_punctuation: false, punctuation_follows_language: true, traditional: false, learning: true,
  associations: true, correction: false, mode_indicator: true, show_status_window: true, collect_temporary_words: true,
  fuzzy_enabled: false, fuzzy_retroflex: true, fuzzy_n_l: false, fuzzy_nasal_finals: false,
};
const appearance = { theme: "light", accent: "bamboo", vertical_candidates: false, font_size: 18, candidate_limit: 5 };
const shortcuts = {
  toggle_language: "Shift", toggle_punctuation: "Ctrl + .", toggle_script: "Ctrl + Shift + F",
  toggle_width: null, switch_account: "Ctrl + Alt + Q", rare_character: "Ctrl + Alt + R", symbols: "Ctrl + Alt + S", handwriting: null,
  candidate_page_up: "PageUp", candidate_page_down: "PageDown", dismiss_association: "Space",
};
const term = { simplified: "春风", traditional: "春風", pinyin: "chun feng" };
const otherTerm = { simplified: "工作", traditional: "工作", pinyin: "gong zuo" };
const account = (id, name) => ({
  id, name, data: {
    input: { ...input }, appearance: { ...appearance }, shortcuts: { ...shortcuts },
    user_words: [], temporary_words: [], frequencies: {},
  },
});
const personal = account("personal", "默认账号");
const work = account("work", "工作");
personal.data.user_words = [{ word: term, weight: 65 }];
personal.data.frequencies = { 春风: 4 };
work.data.temporary_words = [
  { word: otherTerm, observations: 2 },
  { word: { simplified: "春雨", traditional: "春雨", pinyin: "chun yu" }, observations: 1 },
  { word: { simplified: "山泉", traditional: "山泉", pinyin: "shan quan" }, observations: 1 },
];
work.data.appearance = { ...appearance, accent: "indigo" };

function installHostMock({ needsSetup, accounts, base, picker, launch }) {
  const state = { current: launch?.current ?? "personal", default: "personal", accounts, needs_setup: needsSetup };
  if (launch?.legacyShortcuts) {
    const legacy = accounts[0].data.shortcuts;
    delete legacy.toggle_width;
    delete legacy.candidate_page_up;
    delete legacy.candidate_page_down;
    delete legacy.dismiss_association;
    legacy.symbols = "Ctrl + Alt + U";
    accounts[0].data.input.associations = false;
  }
  let configPreview = null;
  let exported = null;
  const mock = window.mock = { calls: [], errors: {}, latency: {}, open: null, save: null, google: [], protocolErrors: [], accounts };
  const stateReply = () => ({
    ...state, accounts: accounts.map(({ id, name, data }) => ({ id, name, data: {
      input: data.input, appearance: data.appearance, shortcuts: data.shortcuts,
      temporary_word_count: data.temporary_words.length,
    } })),
  });
  if (picker) window.settingsMode = "account-picker";
  if (launch?.page) window.settingsPage = launch.page;
  if (launch?.remembered) localStorage.setItem("settings-page", launch.remembered);
  if (launch?.version) window.settingsVersion = launch.version;
  window.ipc = {
    postMessage(raw) {
      const { id, cmd, args } = JSON.parse(raw);
      mock.calls.push({ cmd, args });
      if (cmd === "picker.close") return;
      const manualPreview = cmd === "words.google.preview" && mock.stepPreview;
      if (manualPreview) {
        mock.analyse = () => window.settingsAnalysing(id);
      } else if (cmd === "words.google.preview") {
        setTimeout(() => window.settingsAnalysing(id), (mock.latency[cmd] ?? 0) / 2);
      }
      const reply = () => {
        try {
          if (mock.errors[cmd]) {
            const error = mock.errors[cmd];
            delete mock.errors[cmd];
            throw Error(error);
          }
          const target = args.account_id && state.accounts.find((entry) => entry.id === args.account_id);
          let value;
          switch (cmd) {
            case "state": value = state; break;
            case "wizard.finish":
              Object.assign(target.data.input, args.input);
              Object.assign(target.data.appearance, args.appearance);
              target.name = args.name;
              state.needs_setup = false;
              value = state;
              break;
            case "wizard.skip":
              target.data.input.collect_temporary_words = false;
              state.needs_setup = false;
              value = state;
              break;
            case "account.create":
              state.accounts.push({ id: "new", name: args.name, data: structuredClone(base) });
              value = state;
              break;
            case "account.rename": target.name = args.name; value = state; break;
            case "account.switch": state.current = target.id; value = state; break;
            case "account.default": state.default = target.id; value = state; break;
            case "account.delete": state.accounts.splice(state.accounts.indexOf(target), 1); value = state; break;
            case "settings.input":
            case "settings.appearance":
            case "settings.shortcuts":
              Object.assign(target.data[cmd.split(".")[1]], args.patch);
              value = state;
              break;
            case "file.open": value = mock.open; break;
            case "config.preview": {
              configPreview = null;
              if (args.path.endsWith("broken.json")) throw Error("配置文件损坏");
              if (exported?.path !== args.path) throw Error("配置文件不存在");
              configPreview = { id, ...exported };
              value = { preview_id: id, source_name: exported.name, user_word_count: exported.data.user_words.length,
                sections: exported.sections };
              break;
            }
            case "config.cancel":
              if (args.preview_id === configPreview?.id) configPreview = null;
              value = null;
              break;
            case "config.import":
              if (args.preview_id !== configPreview?.id) throw Error("请先预览");
              state.accounts.push({ id: "imported", name: args.name, data: structuredClone(configPreview.data) });
              state.current = "imported";
              configPreview = null;
              value = state;
              break;
            case "config.export": {
              value = mock.save;
              if (value) {
                const data = structuredClone(base);
                if (args.sections.user_words) data.user_words = structuredClone(target.data.user_words);
                exported = { path: value, name: target.name, sections: args.sections, data };
              }
              break;
            }
            case "words.set_learning": target.data.input.learning = args.enabled; value = { ok: true }; break;
            case "words.set_collection": target.data.input.collect_temporary_words = args.enabled; value = { ok: true }; break;
            case "words.ignore_temporary":
            case "words.delete_temporary":
              target.data.temporary_words = target.data.temporary_words.filter(({ word }) =>
                word.simplified !== args.simplified || word.pinyin !== args.pinyin);
              value = { ok: true };
              break;
            case "words.clear_temporary": target.data.temporary_words = []; value = { ok: true }; break;
            case "words.edit": {
              const item = target.data.user_words.find(({ word }) =>
                word.simplified === args.original.simplified && word.pinyin === args.original.pinyin);
              if (!item) throw Error("词条不存在");
              item.weight = args.word.weight;
              value = { ok: true };
              break;
            }
            case "words.list": {
              const query = (args.query ?? "").trim().toLowerCase();
              const normalize = (pinyin) => pinyin.replace(/[\s']/g, "").replaceAll("ü", "v");
              const pinyin = normalize(query);
              const words = target.data.user_words.filter(({ word }) =>
                word.simplified.toLowerCase().includes(query) || word.traditional.toLowerCase().includes(query)
                  || (pinyin && normalize(word.pinyin).includes(pinyin))).sort((a, b) => b.weight - a.weight);
              const pages = Math.max(1, Math.ceil(words.length / 50));
              const page = Math.min(args.page ?? 0, pages - 1);
              value = {
                account_id: target.id, account_name: target.name, active_account_id: state.current,
                accounts: accounts.map(({ id, name }) => ({ id, name })), user_words: words.slice(page * 50, (page + 1) * 50),
                page, pages,
                total_user_words: target.data.user_words.length,
                temporary_words: target.data.temporary_words, learning: target.data.input.learning,
                collection: target.data.input.collect_temporary_words,
              };
              break;
            }
            case "words.google.preview":
            case "words.google.retarget":
            case "words.google.confirm":
            case "words.google.cancel": {
              const expected = mock.google.shift();
              if (cmd !== expected?.cmd || Object.keys(args).length !== Object.keys(expected.args).length
                  || Object.entries(expected.args).some(([key, value]) => args[key] !== value)) {
                const message = `意外的 Google 导入请求 ${cmd}（${args.account_id}）`;
                mock.protocolErrors.push(message);
                throw Error(message);
              }
              value = expected.value;
              if (expected.add) {
                for (let index = 1; index <= expected.add; index++) {
                  const simplified = `导入词${index}`;
                  target.data.user_words.push({ word: { simplified, traditional: simplified, pinyin: "dao ru ci" }, weight: 50 });
                }
              }
              break;
            }
            default: throw Error(`未模拟的命令 ${cmd}`);
          }
          window.settingsReply({ id, ok: true, value: structuredClone(value === state ? stateReply() : value), error: null });
        } catch (error) {
          window.settingsReply({ id, ok: false, value: null, error: error.message });
        }
      };
      if (manualPreview) mock.finishPreview = reply;
      else setTimeout(reply, mock.latency[cmd] ?? 0);
    },
  };
}

async function verifyDictionary(page, t) {
  const pane = page.locator("#dictionary-pane");
  const search = pane.getByRole("searchbox");
  await search.fill("CHUN'FE");
  assert.equal(await pane.getByText("春风", { exact: true }).count(), 1);
  await search.fill("'");
  await pane.getByText("没有匹配词条，请更换关键词。").waitFor();
  await search.clear();

  const learning = pane.getByRole("switch", { name: "自动调整词频" });
  await t.error("words.set_learning", "存储暂不可用");
  await learning.click();
  await pane.getByText(/保存失败，已还原/).waitFor();
  assert.equal(await learning.getAttribute("aria-checked"), "true");
  await pane.getByRole("button", { name: "重试", exact: true }).click();
  await page.waitForFunction(() => !settingsUi.getState().accounts[0].data.input.learning);
  await t.click("page/edit");
  assert.equal(await page.getByRole("switch", { name: "自动调频" }).getAttribute("aria-checked"), "false");
  await t.click("page/words", "#sidebar");

  const group = (count, label, start) => ({ count, details: Array.from({ length: Math.min(3, count) },
    (_, index) => ({ line: start + index, label })) });
  const preview = (id, account, file, added, duplicate, invalid, status = "preview") => ({
    status, preview_id: id, account_id: account.id, account_name: account.name, file_name: path.win32.basename(file),
    added: group(added, "导入词", 1), duplicate: group(duplicate, "目标词库已有", 35001),
    invalid: group(invalid, "缺少拼音", 35004), can_confirm: added > 0,
  });
  const command = (action, account, args, value) => ({
    cmd: `words.google.${action}`, args: { account_id: account.id, ...args }, value,
  });
  const first = "C:\\first.txt";
  const replacement = "C:\\sample-large.dic";
  const invalid = "C:\\invalid.dic";
  const broken = "C:\\broken.dic";
  const count = 35000;
  await page.evaluate((responses) => { mock.google = responses; }, [
    command("preview", personal, { path: first }, preview("initial", personal, first, 4, 0, 0)),
    command("retarget", work, { preview_id: "initial" }, preview("work", work, first, 3, 1, 0)),
    command("cancel", work, { preview_id: "work" }, { status: "cancelled" }),
    command("preview", work, { path: replacement }, preview("new-file", work, replacement, count + 1, 3, 120)),
    command("confirm", work, { preview_id: "new-file" }, preview("changed", work, replacement, count, 4, 120, "refreshed")),
    { ...command("confirm", work, { preview_id: "changed" },
      { status: "imported", account_id: work.id, account_name: work.name, added: count, duplicate: 4, invalid: 120 }), add: count },
    command("preview", personal, { path: first }, preview("late", personal, first, 1, 0, 0)),
    command("cancel", personal, { preview_id: "late" }, { status: "cancelled" }),
    command("preview", personal, { path: first }, preview("duplicates", personal, first, 0, 4, 0)),
    command("cancel", personal, { preview_id: "duplicates" }, { status: "cancelled" }),
    command("preview", personal, { path: invalid }, preview("invalid", personal, invalid, 0, 0, 120)),
    command("cancel", personal, { preview_id: "invalid" }, { status: "cancelled" }),
  ]);
  const open = pane.getByRole("button", { name: "导入 Google 拼音词库…" });
  const dialog = pane.getByRole("dialog");
  const target = dialog.getByRole("combobox", { name: "目标账号" });
  const file = dialog.getByRole("button", { name: /词库文件$/ });
  const confirm = dialog.getByRole("button", { name: "确认导入" });
  const stats = dialog.locator("#google-stats strong");
  const selectFile = async (path) => {
    await page.evaluate((value) => { mock.open = value; }, path);
    await file.click();
  };
  const latency = (command, ms) => page.evaluate(({ command, ms }) => { mock.latency[command] = ms; }, { command, ms });
  await open.click();
  assert.equal(await target.inputValue(), personal.id);
  assert.equal(await confirm.isDisabled(), true);
  // Hold each intermediate state until the browser has observed it.
  await page.evaluate(() => { mock.stepPreview = true; });
  await selectFile(first);
  await dialog.getByText("正在读取词库…").waitFor();
  assert.equal(await confirm.isDisabled(), true);
  await page.evaluate(() => mock.analyse());
  await dialog.getByText("正在分析词条…").waitFor();
  await page.evaluate(() => { mock.stepPreview = false; mock.finishPreview(); });
  await latency("words.google.preview", 800);
  await dialog.getByText("first.txt · 目标账号 默认账号").waitFor();
  assert.deepEqual(await stats.allTextContents(), ["4", "0", "0"]);
  assert.equal(await confirm.isEnabled(), true);
  await selectFile(null);
  await dialog.getByText("first.txt · 目标账号 默认账号").waitFor();
  await latency("words.google.retarget", 400);
  await target.selectOption(work.id);
  await dialog.getByText("正在为目标账号更新统计…").waitFor();
  assert.deepEqual(await stats.allTextContents(), []);
  assert.equal(await confirm.isDisabled(), true);
  await dialog.getByText("first.txt · 目标账号 工作").waitFor();
  assert.deepEqual(await stats.allTextContents(), ["3", "1", "0"]);
  await selectFile(replacement);
  await dialog.getByText("正在读取词库…").waitFor();
  assert.deepEqual(await stats.allTextContents(), []);
  await dialog.getByText("sample-large.dic · 目标账号 工作").waitFor();
  assert.deepEqual(await stats.allTextContents(), ["35,001", "3", "120"]);
  for (const title of ["新增 · 将加入", "重复 · 保留已有项", "异常 · 跳过"]) {
    assert.equal(await dialog.getByText(title, { exact: true }).isVisible(), true);
  }
  assert.deepEqual(await dialog.locator("details").evaluateAll((groups) =>
    groups.map((group) => group.querySelectorAll("li").length)), [3, 3, 3]);
  assert.match(await dialog.locator("details").last().innerText(), /第 35004 行 · 缺少拼音/);
  assert.doesNotMatch(await dialog.innerText(), /容量|MiB/);
  const originalViewport = page.viewportSize();
  await page.setViewportSize({ width: 512, height: 384 });
  assert.equal(await dialog.locator(".dialog-body").evaluate((el) => el.scrollHeight > el.clientHeight), true);
  assert.equal(await confirm.evaluate((el) => el.getBoundingClientRect().bottom <= innerHeight), true);
  await page.setViewportSize(originalViewport);
  await confirm.click();
  await dialog.getByRole("alert").getByText(/统计已刷新/).waitFor();
  assert.deepEqual(await stats.allTextContents(), ["35,000", "4", "120"]);
  assert.equal(await page.evaluate(() => mock.accounts[1].data.user_words.length), 0);
  await t.error("words.google.confirm", "存储暂不可用");
  await confirm.click();
  await dialog.getByRole("alert").getByText(/导入失败，可再次确认。存储暂不可用/).waitFor();
  await latency("words.google.confirm", 800);
  await confirm.click();
  const writing = dialog.getByRole("button", { name: "正在导入…" });
  await writing.waitFor();
  assert.equal(await writing.isDisabled(), true);
  assert.equal(await target.isDisabled(), true);
  assert.equal(await file.isDisabled(), true);
  await page.keyboard.press("Escape");
  assert.equal(await dialog.isVisible(), true);
  await dialog.getByText("已向 工作 新增 35,000 条，跳过重复 4 条、异常 120 条。", { exact: true }).waitFor();
  await dialog.getByRole("button", { name: "完成" }).click();
  await pane.getByRole("heading", { name: "工作的用户词库 · 35000" }).waitFor();
  assert.equal((await t.state()).current, personal.id);
  assert.equal(await page.evaluate(() => mock.accounts[0].data.user_words.length), 1);
  assert.equal(await pane.getByRole("button", { name: /导入词\d+ · 编辑/ }).count(), 50);
  await pane.getByRole("button", { name: "下一页" }).click();
  await pane.getByText("第 2 / 700 页").waitFor();
  await search.fill("导入词35000");
  await pane.getByRole("button", { name: "导入词35000 · 编辑" }).click();
  await dialog.getByLabel("词频").fill("75");
  await dialog.getByRole("button", { name: "保存" }).click();
  await pane.getByText("词频 75", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => mock.accounts[1].data.user_words.at(-1).weight), 75);
  await pane.getByRole("button", { name: "返回当前账号词库" }).click();
  await pane.getByText("春风", { exact: true }).waitFor();

  await open.click();
  await page.evaluate(() => { mock.stepPreview = true; });
  await selectFile(first);
  await dialog.getByText("正在读取词库…").waitFor();
  await page.evaluate(() => mock.analyse());
  await dialog.getByText("正在分析词条…").waitFor();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await open.click();
  await page.evaluate(() => { mock.stepPreview = false; mock.finishPreview(); });
  await page.waitForFunction(() => mock.calls.some(({ cmd, args }) => cmd === "words.google.cancel" && args.preview_id === "late"));
  assert.deepEqual(await stats.allTextContents(), []);
  assert.equal(await confirm.isDisabled(), true);
  await latency("words.google.preview", 0);
  await t.error("words.google.preview", "无法读取词库文件");
  await selectFile(broken);
  await dialog.getByRole("alert").getByText("无法读取词库文件").waitFor();
  await selectFile(first);
  await dialog.getByText("first.txt · 目标账号 默认账号").waitFor();
  assert.deepEqual(await stats.allTextContents(), ["0", "4", "0"]);
  await dialog.getByText("没有可新增的词条，请更换文件或目标账号。").waitFor();
  assert.equal(await confirm.isDisabled(), true);
  await selectFile(invalid);
  await dialog.getByText("invalid.dic · 目标账号 默认账号").waitFor();
  assert.deepEqual(await stats.allTextContents(), ["0", "0", "120"]);
  assert.equal(await confirm.isDisabled(), true);
  await page.keyboard.press("Escape");
  await page.locator("#toast").getByText(/已取消导入，词库未写入/).waitFor();
  await page.waitForFunction(() => mock.google.length === 0);
  assert.deepEqual(await page.evaluate(() => mock.protocolErrors), []);
  assert.equal(await open.evaluate((button) => button === document.activeElement), true);
  console.log("通过：Google 原生路径、三组统计及样例、后台状态、重选、换账号、旧预览失效、失败重试、迟到回复、零新增、回执和页尾编辑");
}

async function verifyCandidateShortcuts(page, t, narrow) {
  const up = "candidate_page_up";
  const down = "candidate_page_down";
  const dismiss = "dismiss_association";
  const dialog = page.getByRole("dialog");
  const capture = page.locator("#capture");
  const error = page.locator("#dialog-error");
  const save = t.action("submit");
  const bindings = (key) => t.action(`record/${key}`).locator("..").locator(".binding");
  const preset = page.getByRole("combobox", { name: "翻页键方案" });
  const presetError = page.locator("#paging-error");
  const selectedPreset = () => preset.locator("option:checked").textContent();
  const focused = () => page.locator(":focus").getAttribute("data-action");
  const accountKeys = async (id = "personal") => (await t.state()).accounts.find((entry) => entry.id === id).data.shortcuts;
  const writes = () => page.evaluate(() => mock.calls.filter(({ cmd }) => cmd === "settings.shortcuts").map(({ args }) => args));
  const scroll = () => page.evaluate(() => [scrollX, scrollY, document.querySelector("#popup .dialog-body").scrollTop]);
  const nextFrame = () => page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const submit = async () => { await save.click(); await dialog.waitFor({ state: "hidden" }); };
  const switchTo = async (id) => {
    await t.click("picker");
    await t.click(`switch/${id}`);
    await dialog.waitFor({ state: "hidden" });
    assert.equal((await t.state()).current, id);
  };

  await t.click("page/keys");
  await page.getByRole("heading", { name: "候选窗快捷键" }).waitFor();
  for (const [key, title, cap] of [[up, "上一页", "PageUp"], [down, "下一页", "PageDown"], [dismiss, "拒绝联想", "空格"]]) {
    const edit = t.action(`record/${key}`);
    const row = edit.locator("../..");
    assert.equal(await row.locator("strong").innerText(), title);
    assert.equal(await bindings(key).innerText(), cap);
    await edit.scrollIntoViewIfNeeded();
    const layout = await row.evaluate((el) => {
      const [description, controls] = el.children;
      return {
        stacked: controls.getBoundingClientRect().top >= description.getBoundingClientRect().bottom,
        fits: controls.getBoundingClientRect().right <= document.documentElement.clientWidth,
      };
    });
    assert.deepEqual(layout, { stacked: narrow, fits: true });
  }
  assert.equal(await page.getByText(/开启联想后生效/).isVisible(), true);
  assert.equal((await accountKeys()).symbols, "Ctrl + Alt + U");
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth === innerWidth), true);
  assert.deepEqual(await preset.locator("option").allTextContents(),
    ["PageUp / PageDown（默认）", "- / =", ", / .", "← / →", "自定义"]);
  assert.equal(await selectedPreset(), "PageUp / PageDown（默认）");
  const presetLayout = await preset.evaluate((select) => {
    const row = select.closest(".row");
    const tools = row.querySelector(".tools");
    const caps = row.nextElementSibling.querySelector(".binding");
    const bounds = select.getBoundingClientRect();
    return {
      fullWidth: Math.abs(bounds.width - tools.getBoundingClientRect().width) <= 1,
      alignsWithCaps: Math.abs(bounds.right - caps.getBoundingClientRect().right) <= 1,
      fits: bounds.right <= document.documentElement.clientWidth,
    };
  });
  assert.deepEqual(presetLayout, { fullWidth: narrow, alignsWithCaps: !narrow, fits: true });

  await t.action("record/symbols").focus();
  await page.keyboard.press("Tab");
  assert.equal(await focused(), "record/handwriting");
  await page.keyboard.press("Tab");
  assert.equal(await preset.evaluate((el) => el === document.activeElement), true);
  for (const key of [up, down, dismiss]) {
    await page.keyboard.press("Tab");
    assert.equal(await focused(), `record/${key}`);
  }
  await t.action(`record/${up}`).focus();
  await page.keyboard.press("Enter");
  await dialog.getByRole("heading", { name: "编辑上一页快捷键" }).waitFor();
  assert.equal(await dialog.getByText("当前账号：默认账号").isVisible(), true);
  assert.equal(await capture.evaluate((el) => el === document.activeElement), true);
  assert.equal(await capture.innerText(), "PageUp");
  const pageScroll = await scroll();
  if (narrow) assert.ok(pageScroll[1] > 0);
  await page.keyboard.press("PageDown");
  await nextFrame();
  assert.deepEqual(await scroll(), pageScroll);
  assert.equal(await capture.innerText(), "PageDown");
  assert.match(await error.innerText(), /PageDown 已用于『下一页』/);
  assert.equal(await error.getAttribute("role"), "alert");
  assert.equal(await save.isDisabled(), true);
  await page.keyboard.press("PageUp");
  await nextFrame();
  assert.deepEqual(await scroll(), pageScroll);
  assert.equal(await save.isEnabled(), true);
  await page.keyboard.press("Shift");
  assert.match(await error.innerText(), /此键无法用于上一页/);
  assert.equal(await capture.innerText(), "PageUp");
  await page.keyboard.press("A");
  assert.match(await error.innerText(), /此键无法用于上一页/);
  assert.equal(await capture.innerText(), "PageUp");
  await page.keyboard.press("Alt+Space");
  assert.match(await error.innerText(), /系统保留/);
  await page.keyboard.press("Control+Alt+R");
  assert.match(await error.innerText(), /已用于『生僻字模式』/);
  assert.equal(await save.isDisabled(), true);
  await page.keyboard.press("Tab");
  assert.equal(await focused(), "clear-binding");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert.equal(await focused(), `record/${up}`);
  assert.equal(await bindings(up).innerText(), "PageUp");
  assert.equal((await writes()).length, 0);

  await t.click(`record/${up}`);
  await page.keyboard.press("Control+Alt+T");
  await t.error("settings.shortcuts", "Ctrl + Alt + T 同时用于『上一页』和『符号面板』，请更换按键。");
  await save.click();
  await error.getByText(/符号面板/).waitFor();
  assert.deepEqual(await capture.locator("kbd").allTextContents(), ["Ctrl", "Alt", "T"]);
  await capture.focus();
  await page.keyboard.press("Control+Alt+T");
  await t.error("settings.shortcuts", "磁盘写入失败");
  await save.click();
  await error.getByText("磁盘写入失败").waitFor();
  assert.equal((await accountKeys())[up], undefined);
  assert.equal(await bindings(up).textContent(), "PageUp");
  assert.equal(await save.isEnabled(), true);
  await page.evaluate(() => { mock.latency["settings.shortcuts"] = 300; });
  await save.click();
  assert.equal(await dialog.getByRole("status").innerText(), "正在保存…");
  assert.equal(await save.isDisabled(), true);
  await page.keyboard.press("Escape");
  await page.evaluate(() => {
    document.querySelector('[data-action="submit"]').click();
    document.querySelector('[data-action="picker"]').click();
    settingsUi.navigate("account");
  });
  assert.equal(await t.count("account.switch"), 0);
  assert.equal((await t.state()).current, "personal");
  await dialog.waitFor({ state: "hidden" });
  assert.equal(await focused(), `record/${up}`);
  assert.equal(await page.getByRole("heading", { name: "快捷键", exact: true }).isVisible(), true);
  assert.deepEqual(await writes(), Array.from({ length: 3 }, () => ({
    account_id: "personal", patch: { [up]: "Ctrl + Alt + T" },
  })));
  await page.evaluate(() => { delete mock.latency["settings.shortcuts"]; });

  await t.click(`record/${down}`);
  await page.keyboard.press("PageUp");
  await submit();
  assert.equal((await accountKeys())[down], "PageUp");
  await t.click(`record/${dismiss}`);
  await page.keyboard.press("Control+Alt+J");
  await submit();
  await t.click(`record/${dismiss}`);
  const spaceScroll = await scroll();
  await capture.evaluate((el) => el.addEventListener("click", () => { el.dataset.clicked = "true"; }));
  await page.keyboard.down("Space");
  await page.keyboard.down("Space");
  await page.keyboard.up("Space");
  await nextFrame();
  assert.deepEqual(await scroll(), spaceScroll);
  assert.equal(await capture.getAttribute("data-clicked"), null);
  assert.equal(await capture.evaluate((el) => el === document.activeElement), true);
  assert.equal(await capture.innerText(), "空格");
  await submit();
  assert.deepEqual((await writes()).at(-1), { account_id: "personal", patch: { [dismiss]: "Space" } });
  await t.click(`record/${dismiss}`);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Space");
  assert.equal(await capture.innerText(), "未设置");
  assert.equal((await accountKeys())[dismiss], "Space");
  await submit();
  assert.equal((await accountKeys())[dismiss], null);
  assert.equal(await bindings(dismiss).innerText(), "未设置");
  assert.deepEqual((await writes()).at(-1), { account_id: "personal", patch: { [dismiss]: null } });

  await t.click(`record/${up}`);
  await page.keyboard.press("Control+Alt+Y");
  await page.evaluate(async () => {
    await settingsUi.request("account.switch", { account_id: "work" });
    await settingsUi.refresh();
  });
  await dialog.waitFor({ state: "hidden" });
  assert.equal((await accountKeys())[up], "Ctrl + Alt + T");
  assert.equal(await bindings(up).innerText(), "PageUp");
  assert.equal(await bindings(down).innerText(), "PageDown");
  assert.equal(await selectedPreset(), "PageUp / PageDown（默认）");
  assert.equal(await bindings(dismiss).innerText(), "空格");
  assert.equal(await page.getByText(/开启联想后生效/).count(), 0);
  await t.click(`record/${up}`);
  assert.equal(await dialog.getByText("当前账号：工作").isVisible(), true);
  await page.keyboard.press("Control+Alt+T");
  await submit();
  assert.deepEqual((await writes()).at(-1), { account_id: "work", patch: { [up]: "Ctrl + Alt + T" } });
  const workKeys = await accountKeys("work");
  await switchTo("personal");
  assert.equal(await bindings(dismiss).innerText(), "未设置");
  const beforeReset = await accountKeys();
  const resetStart = (await writes()).length;
  await t.click("reset");
  await dialog.getByText("将『默认账号』的 11 项快捷键恢复为默认值？").waitFor();
  await t.error("settings.shortcuts", "恢复写入失败");
  await save.click();
  await error.getByText("恢复写入失败").waitFor();
  assert.deepEqual(await accountKeys(), beforeReset);
  await submit();
  assert.deepEqual(await accountKeys(), shortcuts);
  assert.equal(await selectedPreset(), "PageUp / PageDown（默认）");
  assert.deepEqual(await accountKeys("work"), workKeys);
  assert.deepEqual((await writes()).slice(resetStart), [
    { account_id: "personal", patch: shortcuts }, { account_id: "personal", patch: shortcuts },
  ]);
  await t.click(`record/${dismiss}`);
  assert.equal(await capture.innerText(), "空格");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });

  const choosePreset = async (value, pair) => {
    const previousWrites = (await writes()).length;
    await preset.selectOption(value);
    await t.saved("settings.shortcuts");
    assert.deepEqual((await writes()).slice(previousWrites), [
      { account_id: "personal", patch: { [up]: pair[0], [down]: pair[1] } },
    ]);
    const saved = await accountKeys();
    assert.deepEqual([saved[up], saved[down], saved[dismiss]], [...pair, "Space"]);
    assert.equal(await preset.inputValue(), value);
  };
  await preset.selectOption("custom");
  await page.keyboard.press("PageDown");
  assert.equal(await save.isDisabled(), true);
  await page.locator("#capture-down").click();
  await page.keyboard.press("PageUp");
  await submit();
  assert.deepEqual((await writes()).at(-1).patch, { [up]: "PageDown", [down]: "PageUp" });
  assert.equal(await selectedPreset(), "自定义");
  await t.click("edit-paging");
  await t.click("clear-binding/" + down);
  assert.equal(await page.locator("#capture-down").innerText(), "未设置");
  await page.keyboard.press("Escape");
  assert.equal((await accountKeys())[down], "PageUp");
  await choosePreset("minus", ["-", "="]);
  await choosePreset("comma", [",", "."]);
  await choosePreset("page", ["PageUp", "PageDown"]);
  await choosePreset("arrows", ["ArrowLeft", "ArrowRight"]);
  assert.equal(await bindings(up).getByRole("img", { name: "左箭头" }).textContent(), "←");
  assert.equal(await bindings(down).getByRole("img", { name: "右箭头" }).textContent(), "→");

  const beforeFailure = await accountKeys();
  await page.evaluate(() => { mock.latency["settings.shortcuts"] = 500; });
  await t.error("settings.shortcuts", "翻页方案写入失败");
  await preset.focus();
  await preset.selectOption("minus");
  assert.equal(await preset.isDisabled(), true);
  assert.equal(await t.action(`record/${up}`).isDisabled(), true);
  assert.equal(await t.action(`record/${down}`).isDisabled(), true);
  await page.evaluate(() => document.querySelector('[data-action="picker"]').click());
  assert.equal(await dialog.isVisible(), false);
  await presetError.getByText(/翻页方案写入失败/).waitFor();
  assert.equal(await preset.inputValue(), "arrows");
  assert.equal(await preset.evaluate((el) => el === document.activeElement), true);
  assert.equal(await bindings(up).innerText(), "←");
  assert.equal(await bindings(down).innerText(), "→");
  assert.deepEqual(await accountKeys(), beforeFailure);
  await page.evaluate(() => { delete mock.latency["settings.shortcuts"]; });

  await t.click(`record/${up}`);
  await page.keyboard.press("ArrowRight");
  assert.match(await error.innerText(), /右箭头 已用于『下一页』/);
  assert.equal(await capture.getByRole("img", { name: "右箭头" }).textContent(), "→");
  assert.equal(await save.isDisabled(), true);
  for (const [key, code, options] of [
    ["_", "Minus", { shiftKey: true }], ["+", "Equal", { shiftKey: true }],
    ["<", "Comma", { shiftKey: true }], [">", "Period", { shiftKey: true }],
    ["-", "NumpadSubtract", { location: 3 }], ["=", "NumpadEqual", { location: 3 }],
    ["Dead", "Period", {}], ["@", "KeyQ", { ctrlKey: true, altKey: true, modifierAltGraph: true }],
    ["é", "Minus", {}],
  ]) {
    await capture.dispatchEvent("keydown", { key, code, ...options });
    assert.equal(await capture.innerText(), "→");
    assert.equal(await save.isDisabled(), true);
  }
  for (const [key, code, cap] of [
    ["-", "Slash", "-"], ["=", "Minus", "="], [",", "KeyM", ","], [".", "Semicolon", "."],
    ["ArrowLeft", "ArrowLeft", "←"],
  ]) {
    await capture.dispatchEvent("keydown", { key, code });
    assert.equal(await capture.innerText(), cap);
    assert.equal(await save.isEnabled(), true);
  }
  await capture.dispatchEvent("keydown", { key: "=", code: "Minus", repeat: true });
  assert.equal(await capture.innerText(), "←");
  await capture.dispatchEvent("keydown", { key: ".", code: "Semicolon" });
  await submit();
  assert.equal(await selectedPreset(), "自定义");
  assert.deepEqual((await writes()).at(-1), { account_id: "personal", patch: { [up]: "." } });
  assert.equal(await bindings(down).innerText(), "→");
  assert.equal(await presetError.textContent(), "");

  await t.click(`record/${down}`);
  await t.click("clear-binding");
  await submit();
  assert.equal(await bindings(down).innerText(), "未设置");
  assert.equal(await selectedPreset(), "自定义");
  await switchTo("work");
  assert.equal(await selectedPreset(), "自定义");
  assert.deepEqual(await accountKeys("work"), workKeys);
  await switchTo("personal");
  assert.equal(await selectedPreset(), "自定义");
  assert.deepEqual([(await accountKeys())[up], (await accountKeys())[down]], [".", null]);
  await t.click(`record/${up}`);
  await page.keyboard.press("ArrowRight");
  await submit();
  assert.deepEqual((await writes()).at(-1), { account_id: "personal", patch: { [up]: "ArrowRight" } });
  await t.click(`record/${up}`);
  await t.click("clear-binding");
  await submit();
  assert.equal(await selectedPreset(), "自定义");
  assert.deepEqual([(await accountKeys())[up], (await accountKeys())[down]], [null, null]);
  const width = "toggle_width";
  assert.equal(await bindings(width).innerText(), "未设置");
  await t.click(`record/${width}`);
  await dialog.getByRole("heading", { name: "编辑切换半角／全角快捷键" }).waitFor();
  await page.keyboard.press("Control+Alt+S");
  assert.match(await error.innerText(), /已用于『符号面板』/);
  assert.equal(await save.isDisabled(), true);
  await page.keyboard.press("Control+Alt+W");
  await submit();
  assert.deepEqual((await writes()).at(-1), { account_id: "personal", patch: { [width]: "Ctrl + Alt + W" } });
  assert.equal((await accountKeys("work"))[width], null);

  await t.click("reset");
  await submit();
  assert.equal(await bindings(width).innerText(), "未设置");
  assert.equal(await selectedPreset(), "PageUp / PageDown（默认）");
  assert.deepEqual(await accountKeys(), shortcuts);
}

(async () => {
  const browser = await chromium.launch({ headless: true, executablePath: browserCandidates.find(existsSync) });
  const pageErrors = [];
  const base = account("base", "默认账号").data;
  const newPage = async (needsSetup, options = {}, picker = false, launch) => {
    const page = await browser.newPage({ viewport: { width: 1120, height: 820 }, ...options });
    page.setDefaultTimeout(3500);
    page.on("pageerror", (error) => pageErrors.push(error.message));
    await page.addInitScript(installHostMock, { needsSetup, accounts: needsSetup ? [personal] : [personal, work], base, picker, launch });
    await page.goto(url);
    return page;
  };
  const testPage = (page) => {
    const action = (id, root = "body") => page.locator(`${root} [data-action="${id}"]`);
    return {
      action,
      click: (id, root) => action(id, root).click(),
      state: () => page.evaluate(() => settingsUi.getState()),
      count: (cmd) => page.evaluate((command) => mock.calls.filter((call) => call.cmd === command).length, cmd),
      saved: (cmd) => page.waitForFunction((command) => mock.calls.some((call) => call.cmd === command) &&
        !document.querySelector('[aria-busy="true"]'), cmd),
      error: (cmd, text) => page.evaluate(([command, message]) => { mock.errors[command] = message; }, [cmd, text]),
    };
  };

  try {
    const release = { version: "0.1.4", build: "123456abcdef", arch: "x64", running: null, runningBuild: null, registrationMismatch: false };
    const first = await newPage(true);
    const f = testPage(first);
    await first.getByRole("dialog").getByText("第 1 / 4 步").waitFor();
    await first.locator("#account-name").fill(" ");
    await f.click("wizard-next");
    assert.match(await first.locator("#dialog-error").innerText(), /1–16/);
    await first.locator("#account-name").fill("  春日  ");
    await f.click("wizard-next");
    await f.click("draft/english/true");
    await f.click("draft/traditional/true");
    await f.click("draft/collect_temporary_words/true");
    await f.click("wizard-next");
    await f.click("draft-look/theme/dark");
    await f.click("draft-look/accent/rose");
    await f.click("wizard-back");
    assert.equal(await f.action("draft/english/true").getAttribute("aria-pressed"), "true");
    await f.click("wizard-back");
    assert.equal(await first.locator("#account-name").inputValue(), "春日");
    await first.keyboard.press("Escape");
    assert.equal(await first.locator("#popup").isVisible(), false);
    assert.equal(await first.evaluate(() => document.documentElement.classList.contains("dark")), false);
    assert.equal(await f.count("wizard.finish"), 0);
    await f.click("wizard", "main");
    assert.equal(await first.locator("#account-name").inputValue(), "默认账号");
    await first.locator("#account-name").fill("春日");
    await f.click("wizard-next");
    await f.click("draft/english/true");
    await f.click("wizard-next");
    await f.click("draft-look/accent/rose");
    await f.click("wizard-next");
    await f.error("wizard.finish", "磁盘写入失败");
    await f.click("submit");
    await first.locator("#dialog-error").getByText("磁盘写入失败").waitFor();
    assert.match(await first.locator(".summary").innerText(), /春日.*英文.*玫瑰/s);
    assert.equal((await f.state()).needs_setup, true);
    await f.click("submit");
    await first.getByRole("heading", { name: "设置已完成" }).waitFor();
    assert.equal(await f.count("wizard.finish"), 2);
    const firstSaved = await first.evaluate(() => mock.accounts[0]);
    assert.equal(firstSaved.name, "春日");
    assert.equal(firstSaved.data.input.western_punctuation, true);
    assert.equal(firstSaved.data.input.collect_temporary_words, false);
    await f.click("try-preview");
    assert.equal(await first.locator(":focus").getAttribute("data-action"), "candidate/0");
    const callsBeforePractice = await first.evaluate(() => mock.calls.length);
    await first.keyboard.press("ArrowRight");
    await first.keyboard.press("Space");
    assert.equal(await first.evaluate(() => mock.calls.length), callsBeforePractice);
    await f.click("wizard", "#sidebar");
    await f.click("wizard-next");
    await f.click("draft/traditional/true");
    await f.click("wizard-next");
    await f.click("wizard-next");
    await f.click("submit");
    await first.getByRole("heading", { name: "设置已完成" }).waitFor();
    const rerun = await first.evaluate(() => mock.accounts[0].data);
    assert.equal(rerun.input.traditional, true);
    assert.deepEqual(rerun.user_words, firstSaved.data.user_words);
    assert.deepEqual(rerun.frequencies, firstSaved.data.frequencies);
    assert.deepEqual(rerun.shortcuts, firstSaved.data.shortcuts);
    console.log("通过：首启四步、回退、Esc、失败保留草稿、一次确认、重跑保留账号数据");

    const skipped = await newPage(true, {}, false, { version: release });
    const s = testPage(skipped);
    await skipped.getByRole("dialog", { name: "欢迎" }).waitFor();
    assert.equal(await skipped.locator(".version-info").count(), 0);
    await s.click("wizard-next");
    await s.click("wizard-next");
    await s.click("draft-look/theme/dark");
    await s.click("wizard-skip");
    await skipped.getByRole("heading", { name: "常规设置" }).waitFor();
    await skipped.getByRole("heading", { name: "版本信息" }).waitFor();
    assert.equal(await skipped.locator(".brand small").innerText(), "发布版本 0.1.4");
    assert.deepEqual(await skipped.locator(".version-info dd").allTextContents(), ["0.1.4", "64 位（x64）", "123456abcdef", "未知", "未知"]);
    assert.equal(await skipped.locator(".version-warning").count(), 0);
    assert.equal(await s.count("wizard.finish"), 0);
    const skippedState = await s.state();
    assert.equal(skippedState.accounts[0].data.appearance.theme, "light");
    assert.equal(skippedState.accounts[0].data.input.collect_temporary_words, false);
    console.log("通过：暂不设置仅接受默认账号，撤销主题草稿并关闭临时词收集");

    const page = await newPage(false, { colorScheme: "light" });
    const t = testPage(page);
    await t.click("page/general");
    assert.deepEqual(await page.locator(".version-info dd").allTextContents(), Array(5).fill("未知"));
    assert.equal(await page.locator(".brand small").count(), 0);
    assert.equal(await page.locator(".version-warning").count(), 0);
    const statusWindow = page.getByRole("switch", { name: "输入状态浮窗" });
    const inputWrites = () => page.evaluate(() => mock.calls.filter(({ cmd }) => cmd === "settings.input").map(({ args }) => args));
    assert.equal(await statusWindow.isChecked(), true);
    await statusWindow.click();
    await t.saved("settings.input");
    assert.equal(await statusWindow.isChecked(), false);
    assert.deepEqual((await inputWrites()).at(-1), { account_id: "personal", patch: { show_status_window: false } });
    const wide = page.locator('[data-action="set/input/full_width/true"]');
    assert.equal(await wide.getAttribute("aria-pressed"), "false");
    await wide.click();
    await t.saved("settings.input");
    assert.deepEqual((await inputWrites()).at(-1), { account_id: "personal", patch: { full_width: true } });
    const follow = page.getByRole("switch", { name: "标点跟随输入模式" });
    assert.equal(await follow.isChecked(), true);
    await follow.click();
    await t.saved("settings.input");
    assert.deepEqual((await inputWrites()).at(-1), { account_id: "personal", patch: { punctuation_follows_language: false } });
    for (const [id, checked] of [["work", true], ["personal", false]]) {
      await t.click("picker");
      await t.click(`switch/${id}`);
      await page.getByRole("dialog").waitFor({ state: "hidden" });
      assert.equal((await t.state()).current, id);
      assert.equal(await statusWindow.isChecked(), checked);
      assert.equal(await follow.isChecked(), checked);
      assert.equal(await wide.getAttribute("aria-pressed"), String(id === "personal"));
    }
    await t.click("reset");
    await t.click("submit", "#popup");
    await page.getByRole("dialog").waitFor({ state: "hidden" });
    assert.equal(await statusWindow.isChecked(), true);
    assert.equal(await follow.isChecked(), true);
    assert.deepEqual((await inputWrites()).at(-1), {
      account_id: "personal",
      patch: { english: false, western_punctuation: false, punctuation_follows_language: true, traditional: false, full_width: false, mode_indicator: true, show_status_window: true },
    });
    assert.equal(await wide.getAttribute("aria-pressed"), "false");
    console.log("通过：状态浮窗、全半角切换、账号隔离和恢复默认");
    await t.click("set/input/traditional/true");
    await t.saved("settings.input");
    await t.click("page/edit");
    assert.equal(await page.getByRole("switch", { name: "平翘舌" }).isDisabled(), true);
    await page.getByRole("switch", { name: "启用模糊音" }).click();
    await page.waitForFunction(() => settingsUi.getState().accounts[0].data.input.fuzzy_enabled);
    assert.equal(await page.getByRole("switch", { name: "平翘舌" }).isDisabled(), false);
    await t.click("page/look");
    assert.match(await page.locator(".candidate").innerText(), /春風/);
    const writesBeforePreview = await t.count("settings.input");
    await t.click("preview-mode/english");
    assert.equal(await page.locator('[data-action="preview-mode/western_punctuation"]').innerText(), ". ,");
    await t.click("preview-mode/traditional");
    assert.match(await page.locator(".candidate").innerText(), /春风/);
    assert.equal(await t.count("settings.input"), writesBeforePreview);
    assert.equal((await t.state()).accounts[0].data.input.traditional, true);
    await t.click("scene/rare");
    assert.match(await page.locator(".candidate").innerText(), /yàn/);
    await t.click("scene/symbol");
    await t.click("symbol-category/math");
    assert.match(await page.locator(".candidate").innerText(), /±/);
    await t.click("symbol-category/common");
    await t.action("candidate/0").focus();
    await page.keyboard.press("ArrowRight");
    assert.equal(await t.action("candidate/1").getAttribute("aria-pressed"), "true");
    await page.keyboard.press("PageDown");
    assert.match(await page.locator(".preview-pager").innerText(), /2 \/ 2/);
    assert.equal(await page.locator("#preview-status").textContent(), "第 2 页，首项 ……");
    await t.click("scene/association");
    assert.match(await page.locator(".candidate").innerText(), /拂面/);
    await t.click("picker");
    await page.keyboard.press("ArrowDown");
    assert.equal(await page.locator(":focus").getAttribute("data-action"), "switch/work");
    await t.error("account.switch", "无法加载目标账号");
    await page.keyboard.press("Enter");
    await page.locator("#dialog-error").getByText("无法加载目标账号").waitFor();
    assert.equal((await t.state()).current, "personal");
    await page.keyboard.press("2");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => settingsUi.getState().current === "work");
    const switched = await t.state();
    assert.equal(switched.accounts[0].data.input.fuzzy_enabled, true);
    assert.equal(switched.accounts[1].data.input.fuzzy_enabled, false);
    assert.match(await page.locator(".candidate").innerText(), /春风/);
    assert.equal(await page.locator("html").getAttribute("data-accent"), "indigo");
    assert.match(await t.action("page/pending").getAttribute("aria-label"), /3 条/);
    await t.click("page/pending");
    await page.locator("#dictionary-pane").getByText("工作", { exact: true }).waitFor();
    await page.getByRole("button", { name: "工作 · 忽略", exact: true }).click();
    await page.getByRole("dialog").getByRole("button", { name: "忽略", exact: true }).click();
    await page.waitForFunction(() => settingsUi.getState().accounts[1].data.temporary_word_count === 2);
    await page.getByRole("button", { name: "春雨 · 忽略", exact: true }).click();
    await page.getByRole("dialog").getByRole("button", { name: "忽略", exact: true }).click();
    await page.waitForFunction(() => settingsUi.getState().accounts[1].data.temporary_word_count === 1);
    assert.equal(await t.count("words.delete_temporary"), 2);
    assert.equal(await t.count("words.ignore_temporary"), 0);
    const clear = page.getByRole("button", { name: "清空临时词库", exact: true });
    await clear.click();
    await page.getByRole("dialog").getByRole("button", { name: "取消", exact: true }).click();
    assert.equal(await page.evaluate(() => mock.accounts[1].data.temporary_words[0].word.simplified), "山泉");
    await clear.click();
    await page.getByRole("dialog").getByRole("button", { name: "清空", exact: true }).click();
    await page.waitForFunction(() => settingsUi.getState().accounts[1].data.temporary_word_count === 0);
    assert.doesNotMatch(await t.action("page/pending").getAttribute("aria-label"), /条/);
    await t.click("page/words");
    await page.getByRole("heading", { name: "词库与词频", exact: true }).waitFor();
    assert.equal(await page.getByText("春风", { exact: true }).count(), 0);
    await t.click("picker");
    await page.keyboard.press("1");
    await page.keyboard.press("Enter");
    await page.getByText("春风", { exact: true }).waitFor();
    assert.equal(await t.action("page/words").getAttribute("aria-current"), "page");
    await verifyDictionary(page, t);
    await t.click("page/account");
    await t.click("new-account");
    await page.locator("#account-name").fill("工作");
    await t.click("submit");
    assert.match(await page.locator("#dialog-error").innerText(), /已存在/);
    await page.locator("#account-name").fill("备用");
    await t.click("submit");
    await page.waitForFunction(() => settingsUi.getState().accounts.some((entry) => entry.name === "备用"));
    await t.click("rename/new");
    await page.locator("#account-name").fill("临时");
    await t.click("submit");
    await page.waitForFunction(() => settingsUi.getState().accounts.some((entry) => entry.name === "临时"));
    await t.click("delete/new");
    await t.click("submit");
    await page.waitForFunction(() => !settingsUi.getState().accounts.some((entry) => entry.id === "new"));
    console.log("通过：七页、输入开关、四种候选、符号分类、预览模式隔离、翻页播报、账号切换隔离、词库角标及账号管理");

    await t.click("page/keys");
    await t.click("record/handwriting");
    await page.keyboard.press("Control+Alt+H");
    await t.click("submit");
    await page.waitForFunction(() => settingsUi.getState().accounts[0].data.shortcuts.handwriting === "Ctrl + Alt + H");
    await t.click("record/symbols");
    await page.keyboard.press("Control+Alt+H");
    assert.match(await page.locator("#dialog-error").innerText(), /已用于『手写匹配』/);
    await page.keyboard.press("Control+Alt+R");
    assert.match(await page.locator("#dialog-error").innerText(), /已用于『生僻字模式』/);
    assert.equal(await t.action("submit").isDisabled(), true);
    await page.keyboard.press("Shift");
    assert.match(await page.locator("#dialog-error").innerText(), /切换中英文/);
    await page.keyboard.press("Control+Alt+T");
    await t.error("settings.shortcuts", "宿主注册失败");
    await t.click("submit");
    await page.locator("#dialog-error").getByText("宿主注册失败").waitFor();
    assert.match(await page.locator("#capture").innerText(), /T/);
    assert.equal((await t.state()).accounts[0].data.shortcuts.symbols, "Ctrl + Alt + S");
    await t.click("submit");
    await page.waitForFunction(() => settingsUi.getState().accounts[0].data.shortcuts.symbols === "Ctrl + Alt + T");
    await t.click("record/symbols");
    await page.keyboard.press("Tab");
    assert.equal(await page.locator(":focus").getAttribute("data-action"), "clear-binding");
    await t.click("clear-binding");
    await t.click("submit");
    await page.waitForFunction(() => settingsUi.getState().accounts[0].data.shortcuts.symbols === null);
    await t.click("reset");
    await t.click("submit");
    await page.waitForFunction(() => settingsUi.getState().accounts[0].data.shortcuts.symbols === "Ctrl + Alt + S");
    console.log("通过：组合键、Shift 抬起、冲突定位、宿主拒绝保留原键与草稿、清除、恢复默认");

    for (const viewport of [{ width: 1120, height: 820 }, { width: 512, height: 384 }]) {
      const candidatePage = await newPage(false, { viewport }, false, { legacyShortcuts: true });
      await verifyCandidateShortcuts(candidatePage, testPage(candidatePage), viewport.width === 512);
      await candidatePage.close();
      console.log(`通过：候选快捷键 ${viewport.width}×${viewport.height}，四组原子预设、单键录制、混搭、冲突、回滚、清除、账号隔离、半角／全角快捷键和恢复默认`);
    }

    await t.click("page/account");
    await t.click("switch/work");
    await page.waitForFunction(() => settingsUi.getState().current === "work");
    await t.click("export");
    assert.equal(await page.getByRole("checkbox", { name: "自动学习词频" }).isChecked(), false);
    await t.click("submit");
    await t.saved("config.export");
    assert.equal(await page.locator("#popup").isVisible(), true);
    await page.evaluate(() => { mock.save = "C:\\config.json"; });
    await t.click("submit");
    await page.getByText("配置已导出。").waitFor();
    await t.click("import");
    await page.evaluate(() => { mock.open = "C:\\broken.json"; });
    await t.click("choose-file");
    await page.locator("#dialog-error").getByText("配置文件损坏").waitFor();
    await page.evaluate(() => { mock.open = "C:\\config.json"; });
    await t.click("choose-file");
    await page.getByRole("heading", { name: "预览配置" }).waitFor();
    assert.match(await page.locator(".summary").innerText(), /来源账号.*工作.*35000 条/s);
    await page.getByRole("dialog").getByRole("button", { name: "取消", exact: true }).click();
    await t.saved("config.cancel");
    await t.click("import");
    await t.click("choose-file");
    await page.getByRole("heading", { name: "预览配置" }).waitFor();
    await page.locator("#account-name").fill("工作");
    await t.click("submit");
    assert.match(await page.locator("#dialog-error").innerText(), /已存在/);
    await page.locator("#account-name").fill("新账号");
    await t.error("config.import", "导入写入失败");
    await t.click("submit");
    await page.locator("#dialog-error").getByText("导入写入失败").waitFor();
    assert.equal(await page.locator("#account-name").inputValue(), "新账号");
    assert.equal((await t.state()).current, "work");
    await t.click("submit");
    await page.waitForFunction(() => settingsUi.getState().current === "imported");
    assert.equal((await t.state()).accounts.length, 3);
    const roundTrip = await page.evaluate(() => {
      const words = mock.accounts.find(({ id }) => id === "imported").data.user_words;
      return { count: words.length, tail: words.at(-1).word.simplified, weight: words.at(-1).weight };
    });
    assert.deepEqual(roundTrip, { count: 35000, tail: "导入词35000", weight: 75 });
    console.log("通过：配置文件选择取消、35,000 条导出再导入、损坏文件重选、取消预览、重名、失败重试及创建后切换");

    await t.click("page/look");
    const palette = {
      bamboo: ["#08786b", "#62dac5"], lake_blue: ["#2265bd", "#86bcff"],
      indigo: ["#6951bc", "#bdacff"], rose: ["#ab3964", "#ff9abb"],
      amber: ["#a34e07", "#ffb675"], graphite: ["#495965", "#b4c2d2"],
    };
    const rootStyle = (name) => page.evaluate((property) => getComputedStyle(document.documentElement).getPropertyValue(property).trim(), name);
    for (const [mode, index] of [["light", 0], ["dark", 1]]) {
      await t.click(`set/appearance/theme/${mode}`);
      await t.saved("settings.appearance");
      for (const [accent, values] of Object.entries(palette)) {
        await t.click(`set/appearance/accent/${accent}`);
        await t.saved("settings.appearance");
        assert.equal(await rootStyle("--accent"), values[index]);
      }
    }
    await t.click("set/appearance/theme/system");
    await t.saved("settings.appearance");
    assert.equal(await rootStyle("--bg"), "#f7f9fa");
    await page.emulateMedia({ colorScheme: "dark" });
    await page.waitForFunction(() => document.documentElement.classList.contains("dark"));
    assert.equal(await rootStyle("--bg"), "#151a20");
    await t.click("set/appearance/theme/light");
    await t.saved("settings.appearance");
    await page.emulateMedia({ colorScheme: "light" });
    await page.emulateMedia({ colorScheme: "dark" });
    assert.equal(await rootStyle("--bg"), "#f7f9fa");
    await t.error("settings.appearance", "无法保存外观");
    await page.evaluate(() => { mock.latency["settings.appearance"] = 250; });
    await t.click("set/appearance/theme/dark");
    assert.equal(await rootStyle("--bg"), "#151a20");
    await page.getByRole("alert").getByText(/保存失败，已还原/).waitFor();
    assert.equal(await rootStyle("--bg"), "#f7f9fa");
    await page.evaluate(() => settingsUi.refresh());
    await page.getByRole("alert").getByText(/保存失败，已还原/).waitFor();
    await t.click("retry");
    await t.saved("settings.appearance");
    assert.equal(await rootStyle("--bg"), "#151a20");
    await page.getByRole("combobox", { name: "候选字号" }).selectOption("24");
    await t.saved("settings.appearance");
    assert.equal(await page.locator(".options button").first().evaluate((item) => getComputedStyle(item).fontSize), "24px");
    await page.getByRole("combobox", { name: "每页候选数" }).selectOption("3");
    await t.saved("settings.appearance");
    assert.equal(await page.locator(".options button").count(), 3);
    await t.click("set/appearance/vertical_candidates/true");
    await t.saved("settings.appearance");
    assert.equal(await page.locator(".options.vertical").count(), 1);
    await page.emulateMedia({ forcedColors: "active" });
    assert.equal(await page.locator(".land").isVisible(), false);
    assert.equal(await page.locator(".candidate").evaluate((item) => getComputedStyle(item).boxShadow), "none");
    await page.emulateMedia({ forcedColors: "none" });
    console.log("通过：12 个主题色值、系统明暗、即时回滚与重试、候选字号／数量／排列及高对比度");

    await page.setViewportSize({ width: 970, height: 760 });
    assert.match(await page.evaluate(() => getComputedStyle(document.body).gridTemplateColumns), /^190px /);
    await page.setViewportSize({ width: 320, height: 420 });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320);
    await page.setViewportSize({ width: 500, height: 480 });
    assert.match(await page.evaluate(() => getComputedStyle(document.body).gridTemplateColumns), /^68px /);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 500);
    assert.match(await page.locator(".themes").evaluate((element) => getComputedStyle(element).gridTemplateColumns), /^\d+px$/);
    await t.action("page/look").focus();
    await page.keyboard.press("Tab");
    assert.equal(await page.locator(":focus").getAttribute("data-action"), "page/keys");
    await page.keyboard.press("Enter");
    assert.equal(await page.locator(":focus").innerText(), "快捷键");
    await t.click("record/symbols");
    await t.action("submit").focus();
    await page.keyboard.press("Tab");
    assert.equal(await page.locator(":focus").getAttribute("aria-label"), "关闭");
    await page.keyboard.press("Shift+Tab");
    assert.equal(await page.locator(":focus").getAttribute("data-action"), "submit");
    await page.keyboard.press("Escape");
    assert.equal(await page.locator(":focus").getAttribute("data-action"), "record/symbols");
    const pickerPage = await newPage(false, { viewport: { width: 260, height: 220 } }, true);
    await pickerPage.getByRole("dialog", { name: "切换账号" }).waitFor();
    await pickerPage.keyboard.press("Escape");
    assert.equal(await testPage(pickerPage).count("picker.close"), 1);
    const pending = await newPage(false, {}, false, { page: "pending", remembered: "look", current: "work" });
    await pending.getByRole("heading", { name: "临时词库", exact: true }).waitFor();
    assert.equal((await testPage(pending).state()).current, "work");
    assert.match(await testPage(pending).action("page/pending").getAttribute("aria-label"), /3 条/);
    const pendingFirstRun = await newPage(true, {}, false, { page: "pending" });
    await pendingFirstRun.getByRole("dialog", { name: "欢迎" }).waitFor();
    await testPage(pendingFirstRun).click("wizard-skip");
    await pendingFirstRun.getByRole("heading", { name: "临时词库", exact: true }).waitFor();
    console.log("通过：临时词启动路由覆盖记忆页、使用当前账号、首启向导优先并回到目标页");
    for (const [version, resolved, warnings] of [
      [{ ...release, running: "0.1.4", runningBuild: release.build }, ["0.1.4", release.build], []],
      [{ ...release, arch: "x86", running: "0.1.3", registrationMismatch: true }, ["0.1.3", "未知"], ["版本或构建号不同", "另一个目录"]],
      [{ ...release, running: "0.1.4", runningBuild: "fedcba654321" }, ["0.1.4", "fedcba654321"], ["版本或构建号不同"]],
      [{ ...release, registrationMismatch: true }, ["未知", "未知"], ["另一个目录"]],
    ]) {
      const versionPage = await newPage(false, { viewport: { width: 320, height: 420 } }, false, { version });
      await versionPage.getByRole("heading", { name: "版本信息" }).waitFor();
      assert.deepEqual(await versionPage.locator(".version-info dd").allTextContents(),
        [release.version, version.arch === "x86" ? "32 位（x86）" : "64 位（x64）", release.build, ...resolved]);
      const messages = await versionPage.locator(".version-warning").allTextContents();
      assert.equal(messages.length, warnings.length);
      warnings.forEach((warning, index) => assert.ok(messages[index].includes(warning)));
      assert.equal(await versionPage.evaluate(() => document.documentElement.scrollWidth), 320);
      await versionPage.close();
    }
    await page.setViewportSize({ width: 320, height: 420 });
    await t.click("page/general");
    assert.equal(await page.locator("html").evaluate((root) => root.classList.contains("dark")), true);
    assert.equal(await page.locator(".version-info").isVisible(), true);
    console.log("通过：首启向导、发布版本、当前使用版本、同版本不同构建、注册目录不一致及窄窗深色布局");
    console.log("通过：970／500／320 像素响应布局、窄窗无横向滚动、Tab／Enter／Esc、原生选择器模式 IPC");
    assert.deepEqual(pageErrors, []);
  } finally {
    await browser.close();
  }
})().catch((error) => { console.error(error); process.exitCode = 1; });
