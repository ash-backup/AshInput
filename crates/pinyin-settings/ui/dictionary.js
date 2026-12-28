(() => {
  "use strict";

  const mounted = new WeakMap();
  const key = ({ simplified, pinyin }) => ({ simplified, pinyin });
  const errorText = (error) => error?.message || String(error);

  function element(tag, { text, className, ...attributes } = {}, ...children) {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    if (className) node.className = className;
    for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
    node.append(...children);
    return node;
  }

  function button(text, action, className = "", label = text) {
    const node = element("button", { text, className, type: "button", "aria-label": label });
    node.addEventListener("click", () => action(node));
    return node;
  }

  function row(title, description, ...controls) {
    return element("div", { className: "row" },
      element("div", {}, element("strong", { text: title }), element("div", { className: "muted", text: description })),
      element("div", { className: "tools" }, ...controls));
  }

  function field(label, input) {
    return element("label", {}, label, input);
  }

  function mount(container, { account_id, page = "words", navigate }) {
    mounted.get(container)?.();
    const ui = window.settingsUi;
    const root = element("section");
    const title = element("h1", { tabindex: "-1" });
    const heading = element("div", { className: "dictionary-heading" }, title);
    const content = element("div");
    const notice = element("p", { role: "status" });
    content.append(heading);
    root.append(content, notice);
    container.replaceChildren(root);
    let view = page;
    let listAccount = account_id;
    let data;
    let query = "";
    let disposed = false;
    let popup;
    let listRevision = 0;
    let searchTimer;
    let renderUsers;

    const request = (command, payload = {}, target = listAccount, onAnalysing) =>
      ui.request(command, { ...payload, account_id: target }, onAnalysing);

    function feedback(message) {
      if (ui.toast) ui.toast(message);
      else notice.textContent = message;
    }

    function destroy() {
      disposed = true;
      clearTimeout(searchTimer);
      popup?.close();
      root.remove();
      if (mounted.get(container) === destroy) mounted.delete(container);
    }
    mounted.set(container, destroy);

    async function reload(page = data?.page ?? 0, updateRows = false) {
      clearTimeout(searchTimer);
      const revision = ++listRevision;
      try {
        const next = await request("words.list", { query: view === "words" ? query : "", page });
        if (disposed || revision !== listRevision) return;
        data = next;
        notice.textContent = "";
        if (updateRows && renderUsers) renderUsers();
        else render();
      } catch (error) {
        if (disposed || revision !== listRevision) return;
        notice.textContent = errorText(error);
        if (!data) content.replaceChildren(heading, button("重试", () => reload()));
      }
    }

    function changePage(next) {
      if (navigate) {
        navigate(next);
        return;
      }
      notice.textContent = "";
      view = next;
      render();
      content.querySelector("h1").focus();
    }

    function toggle(setting, text, description) {
      const control = button("", () => save(!data[setting]), "switch", text);
      control.setAttribute("role", "switch");
      control.setAttribute("aria-checked", data[setting]);
      const retry = button("重试", () => save(!data[setting]));
      retry.hidden = true;
      async function save(enabled) {
        control.disabled = true;
        control.setAttribute("aria-checked", enabled);
        retry.hidden = true;
        notice.textContent = "正在保存…";
        try {
          await request("words.set_" + setting, { enabled });
        } catch (error) {
          if (!disposed) {
            control.setAttribute("aria-checked", data[setting]);
            control.disabled = false;
            retry.hidden = false;
            notice.textContent = "保存失败，已还原。" + errorText(error);
          }
          return;
        }
        if (disposed) return;
        data[setting] = enabled;
        control.disabled = false;
        notice.textContent = "";
        feedback("设置已保存。");
      }
      return row(text, description, control, retry);
    }

    function render() {
      const pending = view === "pending";
      title.textContent = pending ? "临时词库" : "词库与词频";
      if (!data) return;
      const restoreHeadingFocus = document.activeElement === title;
      heading.replaceChildren(title);
      if (pending) {
        renderUsers = undefined;
        const clear = button("清空临时词库", clearTemporary, "flat danger");
        clear.disabled = !data.temporary_words.length;
        heading.append(clear);
        const rows = element("div", { className: "box" });
        for (const { word, observations } of data.temporary_words) {
          rows.append(row(word.simplified, word.pinyin + " · 使用 " + observations + " 次",
            button("忽略", (source) => remove(source, word, "delete_temporary"), "flat", word.simplified + " · 忽略"),
            button("确认加入", (source) => wordForm(source, "confirm_temporary", { word, weight: 50 }),
              "primary", word.simplified + " · 确认加入")));
        }
        if (!rows.childElementCount) rows.append(element("p", { text: "暂时没有待确认的词条。", className: "empty" }));
        content.replaceChildren(heading, element("div", { className: "box" },
          toggle("collection", "自动收集临时词", "只保存在此账号中，确认后才加入用户词库。")),
          element("h2", { text: data.temporary_words.length ? "待确认 · " + data.temporary_words.length : "待确认" }), rows,
          button("查看用户词库", () => changePage("words")));
        if (restoreHeadingFocus) title.focus();
        return;
      }

      heading.append(button("添加词条", (source) => wordForm(source, "add"), "primary"));
      const search = element("input", {
        className: "grow", type: "search", placeholder: "搜索词条或拼音", "aria-label": "搜索词条或拼音",
      });
      search.value = query;
      const results = element("div", { className: "box" });
      const previous = button("上一页", () => reload(data.page - 1, true));
      const next = button("下一页", () => reload(data.page + 1, true));
      const pageStatus = element("span", { role: "status" });
      const pagination = element("nav", { className: "tools dictionary-pagination", "aria-label": "词库分页" }, previous, pageStatus, next);
      const total = element("h2");
      renderUsers = () => {
        results.replaceChildren(...data.user_words.map((item) => {
          const { word, weight } = item;
          return row(word.simplified, word.pinyin,
            element("span", { className: "tag", text: "词频 " + weight }),
            button("编辑", (source) => wordForm(source, "edit", item), "", word.simplified + " · 编辑"),
            button("删除", (source) => remove(source, word, "delete"), "flat danger", word.simplified + " · 删除"));
        }));
        if (!data.user_words.length) results.append(element("p", { className: "empty", text: query.trim()
          ? "没有匹配词条，请更换关键词。"
          : "还没有用户词条，添加词条或从临时词库确认加入。" }));
        total.textContent = (data.account_id === data.active_account_id ? "用户词库" : data.account_name + "的用户词库")
          + " · " + data.total_user_words;
        pagination.hidden = data.pages <= 1;
        previous.disabled = data.page === 0;
        next.disabled = data.page >= data.pages - 1;
        pageStatus.textContent = `第 ${data.page + 1} / ${data.pages} 页`;
      };
      search.addEventListener("input", () => {
        query = search.value;
        listRevision++;
        previous.disabled = next.disabled = true;
        clearTimeout(searchTimer);
        searchTimer = setTimeout(() => reload(0, true), 120);
      });
      renderUsers();
      const pendingCount = data.temporary_words.length;
      const accountAction = data.account_id === data.active_account_id
        ? button(pendingCount ? "临时词库 (" + pendingCount + ")" : "临时词库", () => changePage("pending"))
        : button("返回当前账号词库", () => loadAccount(data.active_account_id));
      content.replaceChildren(heading, element("div", { className: "tools" }, search, accountAction),
        element("div", { className: "dictionary-heading" },
          total,
          button("导入 Google 拼音词库…", google)),
        results, pagination, element("h2", { text: "词频学习" }),
        element("div", { className: "box" },
          toggle("learning", "自动调整词频", "手动词频范围 1–100，数值越大排序越靠前。")));
      if (restoreHeadingFocus) title.focus();
    }

    async function loadAccount(id) {
      listAccount = id;
      query = "";
      data = undefined;
      heading.replaceChildren(title);
      content.replaceChildren(heading, element("p", { role: "status", text: "正在读取词库…" }));
      await reload(0);
      if (!disposed) title.focus();
    }

    function dialog(source, title, fields, confirmText, action, onClose = () => {}, savingText = "正在保存…") {
      const titleId = "dictionary-dialog-title";
      const formId = "dictionary-dialog-form";
      const modal = element("dialog", { "aria-labelledby": titleId });
      const close = button("×", () => modal.close(), "flat", "关闭");
      const header = element("header", {}, element("h2", { id: titleId, text: title }), close);
      const error = element("p", { className: "error danger", role: "alert" });
      error.id = "dictionary-dialog-error";
      const form = element("form", { id: formId, className: "dialog-body", "aria-describedby": error.id }, ...fields);
      const cancel = button("取消", () => modal.close());
      const submit = element("button", { type: "submit", form: formId, text: confirmText, className: "primary" });
      const footer = element("footer", {}, cancel, submit);
      let saving = false;
      modal.append(header, form, error, footer);
      popup = modal;
      modal.addEventListener("cancel", (event) => {
        if (saving) event.preventDefault();
      });
      modal.addEventListener("close", () => {
        if (popup === modal) popup = undefined;
        modal.remove();
        onClose();
        if (!disposed && source.isConnected) source.focus();
      });
      form.addEventListener("submit", async (event) => {
        event.preventDefault();
        if (saving || submit.disabled) return;
        saving = true;
        close.disabled = cancel.disabled = submit.disabled = true;
        submit.textContent = savingText;
        error.textContent = "";
        try {
          await action({ modal, error });
        } catch (failure) {
          error.textContent = errorText(failure);
        } finally {
          saving = false;
          close.disabled = cancel.disabled = submit.disabled = false;
          submit.textContent = confirmText;
          form.dispatchEvent(new Event("dictionary-ready"));
        }
      });
      root.append(modal);
      modal.showModal();
      return { modal, form, error, submit, cancel };
    }

    function saved(modal, message, refresh = true) {
      modal.close();
      if (disposed) return;
      feedback(message);
      if (refresh) reload();
    }

    function wordForm(source, operation, item) {
      const word = item?.word;
      const term = element("input", { required: "", value: word?.simplified ?? "", autofocus: "" });
      const pinyin = element("input", { required: "", value: word?.pinyin ?? "" });
      const weight = element("input", { type: "number", min: "1", max: "100", step: "1", required: "", value: item?.weight ?? 50 });
      const approval = operation === "confirm_temporary";
      dialog(source, approval ? "确认加入用户词库" : word ? "编辑词条" : "添加词条",
        [field("词条", term), field("拼音（音节间用空格）", pinyin), field("词频（1–100）", weight),
          element("p", { text: "同一词条的不同读音共用词频。" })],
        approval ? "加入用户词库" : "保存", async ({ modal }) => {
          const simplified = term.value.trim();
          const change = { word: { simplified, pinyin: pinyin.value, weight: weight.valueAsNumber } };
          if (word) {
            change.original = key(word);
            if (simplified === word.simplified) change.word.traditional = word.traditional;
          }
          await request("words." + operation, change);
          saved(modal, approval ? "已加入用户词库。" : "词条已保存。");
        });
    }

    function remove(source, word, operation) {
      const label = operation === "delete_temporary" ? "忽略" : "删除";
      const scope = {
        delete_temporary: "的本次临时词记录。以后使用时仍可重新收集。",
        delete: "的用户词库词条。基础词典仍可提供该词。",
      }[operation];
      dialog(source, label + "词条",
        [element("p", { text: label + "“" + word.simplified + " · " + word.pinyin + "”将移除“" + data.account_name + "”" + scope })],
        label, async ({ modal }) => {
          await request("words." + operation, key(word));
          saved(modal, "已" + label + "词条。");
        });
    }

    function clearTemporary(source) {
      dialog(source, "清空临时词库",
        [element("p", { text: "将删除“" + data.account_name + "”的全部待确认词条。" })],
        "清空", async ({ modal }) => {
          await request("words.clear_temporary");
          saved(modal, "临时词库已清空。");
        });
    }

    function google(source) {
      const active = data.active_account_id;
      const target = element("select", { "aria-label": "目标账号" });
      for (const account of data.accounts) {
        target.append(element("option", {
          value: account.id, text: account.name + (account.id === active ? "（当前）" : ""),
        }));
      }
      target.value = data.account_id;
      const intro = element("p", { text: "选择 Google 拼音导出的用户词典文本（.txt 或 .dic）。文件在本地预览。" });
      const targetField = field("目标账号 · 用户词库", target);
      const file = button("选择词库文件", chooseFile);
      file.autofocus = true;
      const reading = element("div", { role: "status", className: "line", hidden: "" });
      const progress = element("progress", { "aria-hidden": "true" });
      const progressText = element("span");
      reading.append(progress, progressText);
      const details = element("div", { id: "google-preview" });
      const stats = element("div", { id: "google-stats", className: "import-stats", role: "status", "aria-label": "导入统计", hidden: "" });
      const formatCount = new Intl.NumberFormat("zh-CN");
      let plan;
      let receipt;
      let phase = "";
      const discard = (preview) => {
        if (preview) request("words.google.cancel", { preview_id: preview.preview_id }, preview.account_id).catch(() => {});
      };
      const frame = dialog(source, "导入 Google 拼音词库", [intro, targetField, file, reading, stats, details],
        "确认导入", async ({ modal, error }) => {
          if (receipt) {
            modal.close();
            return;
          }
          if (!canConfirm()) return;
          setPhase("正在导入…");
          try {
            const result = await request("words.google.confirm", { preview_id: plan.preview_id }, target.value);
            if (closed()) {
              if (result.status === "refreshed") discard(result);
              return;
            }
            if (result.status === "refreshed") {
              plan = result;
              error.textContent = "目标词库已变化，统计已刷新。请核对后重新确认。";
            } else if (result.status === "expired") {
              plan = undefined;
              error.textContent = result.message;
            } else {
              receipt = result;
              plan = undefined;
            }
            paint();
          } catch (failure) {
            if (!closed()) error.textContent = "导入失败，可再次确认。" + errorText(failure);
          } finally {
            if (!closed()) setPhase("");
          }
        }, () => {
          discard(plan);
          if (disposed) return;
          if (receipt) {
            if (receipt.account_id === listAccount) reload();
            else loadAccount(receipt.account_id);
          } else {
            feedback("已取消导入，词库未写入。");
          }
        }, "正在导入…");

      function closed() {
        return disposed || !frame.modal.open;
      }

      function canConfirm() {
        return plan?.can_confirm && plan.account_id === target.value;
      }

      function sync() {
        file.disabled = target.disabled = Boolean(phase);
        frame.submit.disabled = Boolean(phase) || !(receipt || canConfirm());
        frame.submit.textContent = receipt ? "完成" : phase === "正在导入…" ? phase : "确认导入";
        frame.cancel.hidden = Boolean(receipt);
      }

      function setPhase(value) {
        phase = value;
        reading.hidden = !value;
        progressText.textContent = value;
        sync();
      }

      function paint() {
        details.replaceChildren();
        stats.replaceChildren();
        stats.hidden = !plan;
        file.textContent = plan ? "更换词库文件" : "选择词库文件";
        file.setAttribute("aria-label", file.textContent);
        if (receipt) {
          intro.hidden = targetField.hidden = file.hidden = true;
          const count = (key) => formatCount.format(receipt[key]);
          details.append(element("p", { role: "status", text:
            `已向 ${receipt.account_name} 新增 ${count("added")} 条，跳过重复 ${count("duplicate")} 条、异常 ${count("invalid")} 条。` }));
        } else if (plan) {
          details.append(element("p", { className: "dictionary-file", text: plan.file_name + " · 目标账号 " + plan.account_name }),
            element("p", { text: "新词的源词频限定在 1–100，缺省为 50。同词的新读音沿用目标词库的手动词频。" }));
          for (const [title, action, rows] of [
            ["新增", "将加入", plan.added], ["重复", "保留已有项", plan.duplicate], ["异常", "跳过", plan.invalid],
          ]) {
            stats.append(element("div", {}, element("strong", { text: formatCount.format(rows.count) }),
              element("div", { text: title + " · " + action })));
            if (rows.details.length) {
              details.append(element("details", { open: "" },
                element("summary", { text: title + "明细" + (rows.count > 3 ? "（前 3 条）" : "") }),
                element("ul", {}, ...rows.details.slice(0, 3).map(({ line, label }) =>
                  element("li", { text: "第 " + line + " 行 · " + label })))));
            }
          }
          if (!plan.can_confirm) details.append(element("p", { className: "note", text: "没有可新增的词条，请更换文件或目标账号。" }));
        }
        sync();
      }

      async function chooseFile() {
        if (phase || receipt) return;
        const previous = plan;
        plan = undefined;
        frame.error.textContent = "";
        setPhase("正在选择词库文件…");
        paint();
        let selected = false;
        try {
          const path = await ui.request("file.open", { kind: "google" });
          if (closed()) { discard(previous); return; }
          if (!path) { plan = previous; return; }
          selected = true;
          discard(previous);
          setPhase("正在读取词库…");
          const result = await request("words.google.preview", { path }, target.value, () => {
            if (!closed()) setPhase("正在分析词条…");
          });
          if (closed()) { discard(result); return; }
          plan = result;
        } catch (failure) {
          if (!closed()) {
            if (!selected) plan = previous;
            frame.error.textContent = errorText(failure);
          } else if (!selected) {
            discard(previous);
          }
        } finally {
          if (!closed()) {
            setPhase("");
            paint();
          }
        }
      }

      frame.form.addEventListener("dictionary-ready", sync);
      target.addEventListener("change", async () => {
        if (phase || receipt || !plan || plan.account_id === target.value) return;
        const previous = plan;
        plan = undefined;
        frame.error.textContent = "";
        setPhase("正在为目标账号更新统计…");
        paint();
        try {
          const result = await request("words.google.retarget", { preview_id: previous.preview_id }, target.value);
          if (closed()) { discard(result); return; }
          plan = result;
        } catch (failure) {
          if (!closed()) frame.error.textContent = errorText(failure);
        } finally {
          if (!closed()) {
            setPhase("");
            paint();
          }
        }
      });
      sync();
    }

    render();
    reload();
    return destroy;
  }

  // The settings shell supplies request and toast, and refreshes shared state after a write.
  // Call the returned cleanup on navigation when the pane is detached.
  window.settingsDictionary = { mount };
})();
