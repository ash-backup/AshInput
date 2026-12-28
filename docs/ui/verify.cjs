const { chromium } = require("playwright-core"),
  assert = require("node:assert/strict"),
  fs = require("node:fs");
(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.BROWSER_EXE || "C:/Program Files/Google/Chrome/Application/chrome.exe",
    headless: true,
  });
  try {
    const url = require("node:url").pathToFileURL(__dirname + "/index.html").href;
    const page = await browser.newPage({ viewport: { width: 1152, height: 920 } });
    page.setDefaultTimeout(3000);
    const errorsFound = [];
    page.on("pageerror", (e) => errorsFound.push(e.message));
    page.on("console", (e) => console.log(e.text()));
    const btn = (id) => page.locator('[data-id="' + id + '"]'),
      click = (id) => btn(id).click();
    await page.goto(url);
    const read = (k) => page.evaluate(k),
      fill = (id, v) => page.locator("#" + id).fill(v),
      text = (s) => page.locator(s).innerText();
    const close = () => btn("close").last().click();
    assert.equal(await text("h1"), "外观与候选窗");
    await click("demo:trad");
    assert.equal(await read("config().trad"), false);
    assert.match(await text(".options"), /春風/);
    await click("next");
    assert.equal(await read("offset"), 5);
    await page.keyboard.press("PageUp");
    assert.equal(await read("offset"), 0);
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Space");
    assert.match(await text("#toast"), /春峰/);
    await click("scene:1");
    assert.match(await text(".options"), /yàn/);
    await click("theme:1");
    await click("color:2");
    await click("vertical:1");
    await page.selectOption("#size", "4");
    await page.selectOption("#count", "6");
    assert.equal(await read("config().size"), 24);
    await click("quick");
    await click("switch:1");
    assert.equal(await read("config().size"), 18);
    assert.equal(await read("me().words.length"), 0);
    await click("quick");
    await click("switch:0");
    assert.equal(await read("config().theme"), 1);
    await click("restore");
    await click("reset");
    assert.equal(await read("config().count"), 5);
    console.log("candidate, styles, account isolation, reset OK");
    await click("page:edit");
    assert.equal(await btn("toggle:zh").isDisabled(), true);
    await click("toggle:fuzzy");
    await click("toggle:n");
    await click("page:general");
    await click("western:1");
    await click("preview:2");
    assert.equal(await read("scene"), 2);
    await click("symbol:2");
    assert.match(await text(".options"), /±/);
    await click("page:keys");
    await click("key:2");
    await page.keyboard.press("Control+Alt+q");
    assert.equal(await btn("bind").isDisabled(), true);
    assert.match(await text("#message"), /冲突/);
    await page.keyboard.press("Control+Alt+j");
    await click("bind");
    assert.equal(await read("me().keys[2]"), "Ctrl + Alt + J");
    console.log("input tools & key conflicts OK");
    await click("page:pending");
    await click("approve:0");
    await close();
    assert.equal(await read("me().pending.length"), 3);
    await click("approve:0");
    await click("accept:0");
    assert.equal(await read("me().pending.length"), 2);
    await click("ignore:1");
    await click("drop:1");
    await page.locator("nav [data-id='page:words']").click();
    await fill("query", "xihu");
    assert.match(await text("#results"), /西湖漫步/);
    await click("add");
    await fill("term", "绿意");
    await fill("py", "lü yi");
    await fill("freq", "101");
    await click("saveWord:-1");
    assert.match(await text("#message"), /100/);
    await fill("freq", "92");
    await click("saveWord:-1");
    assert.match(await text("#results"), /lv yi/);
    await click("add");
    await fill("term", "绿意");
    await fill("py", "lv yi");
    await click("saveWord:-1");
    assert.match(await text("#message"), /已存在/);
    await close();
    await click("word:4");
    await fill("freq", "77");
    await click("saveWord:4");
    await click("remove:1");
    await click("delete:1");
    assert.equal(await read("me().words.length"), 4);
    console.log("pending confirm/cancel/ignore & word add/dup/edit/search/delete OK");
    await click("page:account");
    await click("export");
    const download = page.waitForEvent("download");
    await click("download");
    const copy = fs.readFileSync(await (await download).path());
    assert.equal("pending" in JSON.parse(copy), false);
    await click("import");
    const upload = (v) =>
      page.locator("#upload").setInputFiles({ name: "x.json", mimeType: "application/json", buffer: v });
    await upload(Buffer.from('{"format":"ime-ui-demo-v1","keys":[],"name":"malformed"}'));
    await page.waitForFunction(() => document.querySelector("#message").innerText.includes("无效"));
    await upload(copy);
    await page.waitForSelector("#username");
    await fill("username", "工作");
    await click("confirmImport");
    assert.match(await text("#message"), /不重复/);
    await fill("username", "副本");
    await click("confirmImport");
    assert.deepEqual(await read("me().words"), await read("profiles[0].words"));
    assert.equal(await read("me().pending.length"), 0);
    assert.deepEqual(await read("me().settings"), await read("profiles[0].settings"));
    console.log("file download/parse, reject malformed, name conflict, new copy OK");
    await click("guide");
    await fill("username", "向导账号");
    await click("step:0");
    await page.selectOption("#lang", "1");
    await click("step:1");
    await page.selectOption("#scheme", "1");
    await click("back:1");
    assert.equal(await page.inputValue("#lang"), "1");
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !document.documentElement.classList.contains("dark"));
    assert.equal(await read("me().name"), "副本");
    await click("guide");
    await click("step:0");
    await click("step:1");
    await page.selectOption("#palette", "3");
    await click("step:2");
    await click("step:3");
    assert.equal(await read("config().color"), 3);
    console.log("wizard back/escape restore/finish OK");
    await click("page:words");
    await click("add");
    await fill("term", "绿意");
    await fill("py", "lu yi");
    await fill("freq", "63");
    await click("saveWord:-1");
    assert.deepEqual(await read('me().words.filter(w=>w[0]==="绿意").map(w=>w[2])'), [63, 63]);
    await click("page:look");
    await click("theme:2");
    await page.emulateMedia({ colorScheme: "dark" });
    await page.waitForFunction(() => document.documentElement.classList.contains("dark"));
    await page.emulateMedia({ colorScheme: "light" });
    await page.waitForFunction(() => !document.documentElement.classList.contains("dark"));
    console.log("shared frequency and system theme OK");
    await page.reload();
    await click("page:words");
    const snapshot = await read("structuredClone(profiles)");
    const stats = () => page.locator("#google-stats strong").allTextContents();
    const googleUpload = (name, buffer) =>
      page.locator("#google-file").setInputFiles({ name, mimeType: "text/plain", buffer });
    const waitGooglePreview = () => page.waitForSelector("#google-stats");
    await click("googleImport");
    await click("sampleGoogle");
    await waitGooglePreview();
    assert.deepEqual(await stats(), ["2", "2", "1"]);
    await page.locator("#google-preview summary").nth(1).click();
    assert.match(await text("#google-preview"), /目标词库已有[\s\S]*文件内重复/);
    await page.locator("#google-preview summary").nth(2).click();
    assert.match(await text("#google-preview"), /第 5 行 · 词条或拼音格式不符/);
    await page.keyboard.press("Escape");
    assert.match(await text("#toast"), /已取消词库导入/);
    assert.deepEqual(await read("profiles"), snapshot);

    await click("googleImport");
    await googleUpload("配置.json", copy);
    assert.match(await text("#message"), /账号与配置/);
    await googleUpload("损坏.dic", Buffer.from([0xff, 0xff, 0x00]));
    await page.waitForFunction(() => document.querySelector("#message").innerText.includes("无法读取"));
    await googleUpload("全重复.txt", Buffer.from("春风\t1000\tchun\tfeng"));
    await waitGooglePreview();
    assert.deepEqual(await stats(), ["0", "1", "0"]);
    assert.equal(await btn("saveGoogle").isDisabled(), true);
    await click("replaceGoogle");
    await page.selectOption("#google-target", "1");
    const text16 = "春风\t1000\tchun\tfeng\r\n春风 chuan feng\r\n白露 32 bai'lu";
    await googleUpload("用户词典.dic", Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(text16, "utf16le")]));
    await waitGooglePreview();
    assert.equal(await page.inputValue("#google-target"), "1");
    assert.deepEqual(await stats(), ["3", "0", "0"]);
    await page.selectOption("#google-target", "0");
    assert.deepEqual(await stats(), ["2", "1", "0"]);
    await click("saveGoogle");
    assert.match(await text("#popup"), /示例账号.*新增 2 条.*重复 1 条/);
    await page.keyboard.press("Escape");
    assert.equal(await btn("googleImport").evaluate((el) => el === document.activeElement), true);
    assert.deepEqual(await read('me().words.filter(([word]) => word === "春风")'), [
      ["春风", "chun feng", 85],
      ["春风", "chuan feng", 85],
    ]);

    await click("googleImport");
    await click("sampleGoogle");
    await waitGooglePreview();
    await page.selectOption("#google-target", "1");
    const beforeRetry = await read("structuredClone(profiles)");
    await page.locator("#google-fail").check();
    await click("saveGoogle");
    assert.match(await text("#message"), /导入失败，未写入“工作”/);
    assert.deepEqual(await read("profiles"), beforeRetry);
    await page.locator("#google-fail").uncheck();
    await click("saveGoogle");
    assert.match(await text("#popup"), /工作.*新增 3 条.*重复 1 条、异常 1 条/);
    await page.getByRole("button", { name: "完成", exact: true }).click();
    assert.equal(await read("active"), 0);
    assert.deepEqual(await read("profiles[0]"), beforeRetry[0]);
    const work = await read("profiles[1]");
    assert.deepEqual(work, {
      ...beforeRetry[1],
      words: [["春风", "chun feng", 50], ["山间邮局", "shan jian you ju", 50], ["白露", "bai lu", 50]],
    });
    await click("googleImport");
    await click("sampleGoogle");
    await waitGooglePreview();
    await page.selectOption("#google-target", "1");
    assert.deepEqual(await stats(), ["0", "4", "1"]);
    assert.equal(await btn("saveGoogle").isDisabled(), true);
    await page.getByRole("button", { name: "取消", exact: true }).click();
    assert.deepEqual(await read("profiles[1]"), work);
    console.log("Google dictionary upload, scope, preview, duplicate policy, cancel, failure/retry and success OK");

    for (const [width, height, deviceScaleFactor] of [
      [1152, 920, 1],
      [1024, 720, 1.25],
      [910, 512, 1.5],
      [640, 360, 2],
      [512, 384, 2],
    ]) {
      const test = await browser.newPage({ viewport: { width, height }, deviceScaleFactor });
      await test.goto(url);
      const errors = await test.evaluate(async () => {
        const bad = [];
        function check(key) {
          const nodes = [
            document.documentElement,
            ...document.querySelectorAll(
              "aside,main,.row,.options,.stage,.candidate,.themes,.theme,.display,.code,.segment,.box,.swatches,dialog[open],.dictionary-heading,.dictionary-stats",
            ),
          ];
          for (const el of nodes)
            if (el.scrollWidth > el.clientWidth + 1)
              bad.push([key, el.tagName + "." + el.className, el.scrollWidth - el.clientWidth]);
        }
        for (const key of Object.keys(pages)) {
          navigate(key);
          check(key);
        }
        navigate("look");
        for (const vertical of [false, true])
          for (const scene of [0, 1, 2, 3]) {
            Object.assign(config(), { count: 9, size: 24, vertical });
            dispatch("scene:" + scene);
            check("candidate" + vertical + scene);
          }
        dispatch("guide");
        for (let i = 0; i <= 3; i++) {
          wizard(i);
          check("wizard" + i);
        }
        popup.close();
        navigate("words");
        googleSource();
        check("googleSource");
        await googleRead(new File([googleExample], "google-pinyin-demo.txt"), true);
        check("googlePreview");
        const confirm = $('[data-id="saveGoogle"]').getBoundingClientRect();
        const dialog = popup.getBoundingClientRect();
        if (confirm.bottom > dialog.bottom || confirm.top < dialog.top) bad.push(["googlePreview", "confirm outside dialog"]);
        popup.close();
        return bad;
      });
      console.log(width, deviceScaleFactor, "overflows", JSON.stringify(errors));
      assert.deepEqual(errors, []);
      await test.close();
    }
    const c = await page.evaluate(() => {
      const L = (h) =>
        h
          .slice(1)
          .match(/../g)
          .map((v) => parseInt(v, 16) / 255)
          .map((x) => (x <= 0.04045 ? x / 12.92 : Math.pow((x + 0.055) / 1.055, 2.4)))
          .reduce((s, x, i) => s + x * [0.2126, 0.7152, 0.0722][i], 0.05);
      const r = (a, b) => Math.max(L(a), L(b)) / Math.min(L(a), L(b));
      return colors.map(([name, light, dark]) =>
        [name, r(light, "#ffffff"), r(dark, "#111b20"), r(dark, "#222931")].map((a) =>
          a.toFixed ? +a.toFixed(2) : a,
        ),
      );
    });
    console.log(c);
    assert.ok(c.every(([, light, dark, card]) => Math.min(light, dark, card) >= 4.5));
    assert.deepEqual(errorsFound, []);
  } finally {
    await browser.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
