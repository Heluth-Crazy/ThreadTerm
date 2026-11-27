(() => {
  // ../../desktop/src/pagePickerScript.ts
  function pagePickerScript(action, target, flash, point, edit) {
    const key = /* @__PURE__ */ Symbol.for("threadterm.pagePicker");
    const w = window, old = w[key];
    if (action === "cancel") {
      old?.cancel?.();
      return true;
    }
    const clean = (v, n) => typeof v === "string" ? v.replace(/[\u0000-\u001f\u007f-\u009f]/g, " ").replace(/\s+/g, " ").trim().slice(0, n) : "";
    const copy = (en, cn) => edit?.zh ? cn : en;
    const clamp = (n, a, b) => Math.min(b, Math.max(a, n));
    const box = (r) => ({
      x: r.left,
      y: r.top,
      width: Math.max(0, r.width),
      height: Math.max(0, r.height)
    });
    const pass = (e) => e.tagName.toLowerCase() === "input" && clean(e.getAttribute("type"), 20).toLowerCase() === "password";
    const esc = (v) => window.CSS?.escape ? window.CSS.escape(v) : v.replace(/[^a-zA-Z0-9_-]/g, "\\$&");
    const sel = (e) => {
      const one = (s2) => {
        try {
          return s2.length > 0 && s2.length <= 500 && document.querySelectorAll(s2).length === 1 && document.querySelector(s2) === e;
        } catch {
          return false;
        }
      };
      if (!pass(e) && e.id && one(`#${esc(e.id)}`)) return `#${esc(e.id)}`;
      if (e === document.documentElement && one("html")) return "html";
      if (!pass(e))
        for (const n of ["data-testid", "data-test", "data-cy"]) {
          const v = e.getAttribute(n), s2 = v ? `[${n}="${esc(v)}"]` : "";
          if (one(s2)) return s2;
        }
      const p = [];
      for (let n = e; n && n !== document.documentElement && p.join(" > ").length <= 500; n = n.parentElement) {
        const same = n.parentElement ? Array.from(n.parentElement.children).filter((c) => c.tagName === n.tagName) : [];
        p.unshift(
          same.length > 1 ? `${n.tagName.toLowerCase()}:nth-of-type(${same.indexOf(n) + 1})` : n.tagName.toLowerCase()
        );
        const s2 = p.join(" > ");
        if (one(s2)) return s2;
      }
      const s = p.join(" > ");
      return one(s) ? s : "";
    };
    const attrs = (e) => {
      const out = {};
      if (pass(e)) return out;
      for (const n of [
        "id",
        "class",
        "data-testid",
        "data-test",
        "data-cy",
        "name",
        "type",
        "role",
        "aria-label",
        "href",
        "src",
        "alt",
        "placeholder",
        "title"
      ]) {
        const v = e.getAttribute(n);
        if (v !== null) out[n] = clean(v, 300);
      }
      return out;
    };
    const label = (e) => {
      const tag = e.tagName.toLowerCase();
      if (pass(e)) return "input";
      const role = clean(e.getAttribute("role"), 40) || (["button", "a", "img", "input", "select", "textarea"].includes(tag) ? tag : "");
      const name = clean(
        e.getAttribute("aria-label") || e.getAttribute("alt") || e.getAttribute("title") || e.textContent,
        110
      );
      if (tag === "a" && name)
        return `${role || "a"} "${name}"${e.getAttribute("href") ? ` \u2192 ${clean(e.getAttribute("href"), 80)}` : ""}`.slice(
          0,
          160
        );
      return role && name ? `${role} "${name}"`.slice(0, 160) : clean(
        `${tag}${e.id ? `#${e.id}` : ""}${e.classList.length ? `.${Array.from(e.classList).slice(0, 2).join(".")}` : ""}`,
        160
      );
    };
    const hints = (e) => {
      if (pass(e)) return {};
      try {
        const comps = [];
        const add = (v) => {
          const s = clean(v, 80);
          if (s && !comps.includes(s) && comps.length < 6) comps.push(s);
        };
        const pos = (v) => Number.isSafeInteger(v) && Number(v) > 0 ? Number(v) : void 0;
        let source;
        const set = (f, l, c, framework) => {
          const file2 = clean(f, 400);
          if (file2)
            source = { file: file2, ...pos(l) ? { line: pos(l) } : {}, ...pos(c) ? { column: pos(c) } : {}, framework };
        };
        const file = e.getAttribute("data-inspector-relative-path") || e.getAttribute("data-source-file"), packed = e.getAttribute("data-insp-path") || e.getAttribute("data-v-inspector");
        if (file)
          set(
            file,
            Number(e.getAttribute("data-inspector-line") || e.getAttribute("data-source-line")),
            Number(e.getAttribute("data-inspector-column")),
            "attribute"
          );
        else if (packed) {
          const m = packed.match(/^(.*?):(\d+)(?::(\d+))?$/);
          if (m) set(m[1], Number(m[2]), m[3] ? Number(m[3]) : void 0, "attribute");
        }
        const r = e, k = Object.keys(r).find((n) => n.startsWith("__reactFiber$"));
        if (k) {
          let f = r[k];
          for (let i = 0; f && i < 12; i++, f = f.return) {
            add(f.type?.displayName || f.type?.name);
            if (!source && f._debugSource?.fileName)
              set(f._debugSource.fileName, f._debugSource.lineNumber, f._debugSource.columnNumber, "react");
          }
        }
        const vue = r.__vueParentComponent;
        if (vue) {
          add(vue.type?.__name || vue.type?.name);
          if (!source && vue.type?.__file) set(vue.type.__file, void 0, void 0, "vue");
        }
        const sv = r.__svelte_meta;
        if (!source && sv?.loc?.file) set(sv.loc.file, sv.loc.line, sv.loc.column, "svelte");
        return { ...source ? { source } : {}, ...comps.length ? { components: comps } : {} };
      } catch {
        return {};
      }
    };
    const picked = (e) => {
      const a = attrs(e), text = pass(e) ? "" : clean(e.textContent, 200), tag = e.tagName.toLowerCase(), html = (v) => v.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
      const computedStyles = {}, styles = {};
      if (!pass(e)) try {
        const style = getComputedStyle(e);
        for (const name of ["color", "background-color", "font-size", "font-family", "display", "position"]) computedStyles[name] = clean(style.getPropertyValue(name), 1e3);
        for (const name of ["color", "background-color", "font-size", "font-family", "display", "position", "font-weight", "line-height", "width", "height", "padding-top", "padding-right", "padding-bottom", "padding-left", "margin-top", "margin-right", "margin-bottom", "margin-left", "row-gap", "column-gap", "border-top-left-radius", "border-top-color", "opacity", "z-index", "transform", "visibility"]) styles[name] = clean(style.getPropertyValue(name), 1e3);
        for (let index = 0; index < style.length && Object.keys(styles).length < 300; index++) {
          const name = style.item(index);
          if (!(name in styles) && /^[a-z-]{1,80}$/.test(name)) styles[name] = clean(style.getPropertyValue(name), 1e3);
        }
      } catch {
      }
      return {
        type: "element",
        selector: sel(e),
        tag,
        label: label(e),
        ...text ? { text } : {},
        attributes: a,
        html: clean(
          `<${tag}${Object.entries(a).map(([k, v]) => ` ${k}="${html(v)}"`).join("")}>${html(text)}`,
          600
        ),
        rect: box(e.getBoundingClientRect()),
        ...Object.keys(computedStyles).length ? { computedStyles } : {},
        ...Object.keys(styles).length ? { styles } : {},
        ...hints(e)
      };
    };
    let markHost, pinHost, pinUpdate, timer, update;
    const clear = () => {
      if (timer) clearTimeout(timer);
      timer = void 0;
      if (update) {
        window.removeEventListener("scroll", update, true);
        window.removeEventListener("resize", update);
      }
      update = void 0;
      markHost?.remove();
      markHost = void 0;
    };
    const setPins = (pins) => {
      if (pinUpdate) {
        window.removeEventListener("scroll", pinUpdate, true);
        window.removeEventListener("resize", pinUpdate);
        pinUpdate = void 0;
      }
      pinHost?.remove();
      pinHost = void 0;
      if (!pins.length) return;
      const host = document.createElement("div");
      host.style.cssText = "position:fixed;inset:0;z-index:2147483646;pointer-events:none;";
      const origin = { x: window.scrollX, y: window.scrollY }, badges = [];
      for (const pin of pins) {
        let element = null;
        try {
          element = pin.target.selector ? document.querySelector(pin.target.selector) : null;
        } catch {
        }
        const rect = element ? box(element.getBoundingClientRect()) : pin.target.rect;
        if (!rect) continue;
        const badge = document.createElement("span");
        badge.textContent = String(pin.number);
        badge.style.cssText = `position:fixed;left:${rect.x}px;top:${rect.y}px;transform:translate(-45%,-45%);min-width:18px;height:18px;border-radius:9px;background:Highlight;color:HighlightText;text-align:center;font:12px/18px system-ui;box-shadow:0 0 0 2px Canvas;`;
        host.append(badge);
        badges.push({ badge, element, rect });
      }
      pinUpdate = () => {
        for (const pin of badges) {
          const rect = pin.element?.isConnected ? box(pin.element.getBoundingClientRect()) : { ...pin.rect, x: pin.rect.x - (window.scrollX - origin.x), y: pin.rect.y - (window.scrollY - origin.y) };
          pin.badge.style.left = `${rect.x}px`;
          pin.badge.style.top = `${rect.y}px`;
        }
      };
      pinUpdate();
      document.documentElement.append(host);
      pinHost = host;
      window.addEventListener("scroll", pinUpdate, true);
      window.addEventListener("resize", pinUpdate);
    };
    const mark = (r, f) => {
      clear();
      if (!r) return true;
      let e;
      if (r.selector)
        try {
          e = document.querySelector(r.selector) || void 0;
        } catch {
          return false;
        }
      if (r.selector && !e || !e && !r.rect) return false;
      if (e && f) e.scrollIntoView({ block: "center", inline: "center", behavior: "auto" });
      markHost = document.createElement("div");
      markHost.style.cssText = "position:fixed;pointer-events:none;z-index:2147483647;outline:3px solid #5b8cff;outline-offset:2px;border-radius:2px;";
      update = () => {
        if (e && !e.isConnected) {
          if (markHost) markHost.style.display = "none";
          return;
        }
        const b = e ? box(e.getBoundingClientRect()) : r.rect;
        if (b && markHost) {
          markHost.style.left = `${b.x}px`;
          markHost.style.top = `${b.y}px`;
          markHost.style.width = `${b.width}px`;
          markHost.style.height = `${b.height}px`;
        }
      };
      update();
      document.documentElement.append(markHost);
      window.addEventListener("scroll", update, true);
      window.addEventListener("resize", update);
      if (f) timer = setTimeout(clear, 1500);
      return true;
    };
    if (action === "mark") {
      old?.clear?.();
      const pins = edit?.pins, pinControl = old?.pins ?? setPins;
      w[key] = { ...old, mark, clear, pins: pinControl };
      if (pins) pinControl(pins);
      return mark(target, flash);
    }
    if (action === "at") {
      old?.cancel?.();
      old?.clear?.();
      if (!point || !Number.isFinite(point.x) || !Number.isFinite(point.y) || point.x < 0 || point.y < 0 || point.x > innerWidth || point.y > innerHeight) return null;
      const element = document.elementsFromPoint(point.x, point.y).find((value) => value instanceof Element);
      return element ? {
        url: location.href,
        title: clean(document.title, 200),
        viewport: { width: innerWidth, height: innerHeight },
        target: picked(element)
      } : null;
    }
    if (action === "inspect") {
      if (!target?.selector) return null;
      let element = null;
      try {
        element = document.querySelector(target.selector);
      } catch {
        return null;
      }
      if (!element || pass(element)) return null;
      const history = old?.css ?? /* @__PURE__ */ new Map();
      w[key] = { ...old, css: history };
      if (edit?.revert && !edit.property) {
        for (const item of history.values()) {
          if (item.inline) item.element.style.setProperty(item.property, item.inline, item.priority);
          else item.element.style.removeProperty(item.property);
        }
        history.clear();
      }
      const property = edit?.property, node = element, keyFor = property ? `${target.selector}\0${property}` : "";
      if (property && /^[a-z-]{1,80}$/.test(property)) {
        let item = history.get(keyFor);
        if (!item || item.element !== node || !item.element.isConnected) {
          if (item?.element.isConnected) {
            if (item.inline) item.element.style.setProperty(item.property, item.inline, item.priority);
            else item.element.style.removeProperty(item.property);
          }
          item = { element: node, property, before: clean(getComputedStyle(node).getPropertyValue(property), 1e3), inline: node.style.getPropertyValue(property), priority: node.style.getPropertyPriority(property) };
          history.set(keyFor, item);
        }
        if (edit?.revert) {
          if (item.inline) node.style.setProperty(property, item.inline, item.priority);
          else node.style.removeProperty(property);
          history.delete(keyFor);
        } else if (typeof edit.value === "string") node.style.setProperty(property, clean(edit.value, 1e3));
      }
      const result = picked(element);
      return { styles: result.styles ?? {}, cssEdits: [...history.values()].map((item) => ({ property: item.property, before: item.before, after: clean(getComputedStyle(item.element).getPropertyValue(item.property), 1e3) })) };
    }
    old?.cancel?.();
    old?.clear?.();
    return new Promise((resolve) => {
      let done = false, hover = null, selections = [], textEdits = [], clickTimer, editor, down = null, point2 = { x: innerWidth / 2, y: innerHeight / 2 }, off = () => {
      }, controller;
      const host = document.createElement("div");
      const previousFocus = document.activeElement;
      host.tabIndex = -1;
      host.style.cssText = "position:fixed;inset:0;z-index:2147483647;pointer-events:auto;cursor:crosshair;";
      const shadow = host.attachShadow({ mode: "closed" });
      shadow.innerHTML = '<style>:host{all:initial}#cover{position:fixed;inset:0;touch-action:none}#box{position:fixed;border:2px solid #5b8cff;background:#5b8cff18;pointer-events:none}#chip{position:fixed;max-width:360px;background:#15213b;color:white;padding:3px 6px;font:12px system-ui;pointer-events:none}#area{position:fixed;border:2px dashed #5b8cff;background:#5b8cff18;display:none;pointer-events:none}</style><div id="cover"></div><div id="box"></div><div id="chip"></div><div id="area"></div>';
      document.documentElement.append(host);
      host.focus({ preventScroll: true });
      const cover = shadow.querySelector("#cover"), border = shadow.querySelector("#box"), chip = shadow.querySelector("#chip"), area = shadow.querySelector("#area"), under = (x, y) => document.elementsFromPoint(x, y).find((n) => n !== host && !host.contains(n) && n instanceof Element) || null, stop = (e) => {
        e.preventDefault();
        e.stopPropagation();
      }, paint = (e) => {
        hover = e;
        if (!e) {
          border.style.display = "none";
          chip.style.display = "none";
          return;
        }
        const r = e.getBoundingClientRect();
        border.style.cssText += `;display:block;left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`;
        chip.textContent = `${label(e)} \xB7 ${Math.round(r.width)}\xD7${Math.round(r.height)}`;
        chip.style.cssText += `;display:block;left:${clamp(r.left, 0, Math.max(0, innerWidth - 360))}px;top:${clamp(r.top - 25, 0, Math.max(0, innerHeight - 25))}px`;
      }, finish = (v) => {
        if (done) return;
        done = true;
        if (clickTimer) clearTimeout(clickTimer);
        editor?.remove();
        editor = void 0;
        off();
        const tail = (e) => stop(e);
        for (const t of ["click", "mousedown", "mouseup", "pointerup", "touchend"])
          window.addEventListener(t, tail, true);
        host.remove();
        if (previousFocus instanceof HTMLElement && previousFocus.isConnected)
          previousFocus.focus({ preventScroll: true });
        requestAnimationFrame(
          () => requestAnimationFrame(() => {
            for (const t of ["click", "mousedown", "mouseup", "pointerup", "touchend"])
              window.removeEventListener(t, tail, true);
            if (w[key] === controller) delete w[key];
            resolve(v);
          })
        );
      };
      const finishElements = (current) => {
        if (current) {
          const value = picked(current);
          if (!selections.some((item) => item.selector === value.selector)) selections.push(value);
        }
        const primary = selections[0] ?? (hover ? picked(hover) : void 0);
        if (!primary) return finish(null);
        finish({ url: location.href, title: clean(document.title, 200), viewport: { width: innerWidth, height: innerHeight }, target: primary, ...selections.length ? { elements: selections } : {}, ...textEdits.length ? { textEdits } : {} });
      };
      const editText = () => {
        if (!hover || pass(hover)) return;
        if (hover.children.length) return;
        const before = clean(hover.textContent, 1e3);
        if (!before) return;
        const rect = hover.getBoundingClientRect();
        editor = document.createElement("textarea");
        editor.value = before;
        editor.maxLength = 1e3;
        editor.setAttribute("aria-label", copy("Edit page text", "\u7F16\u8F91\u9875\u9762\u6587\u5B57"));
        editor.style.cssText = `position:fixed;z-index:2147483647;left:${rect.left}px;top:${rect.top}px;width:${Math.max(80, rect.width)}px;height:${Math.max(28, rect.height)}px;box-sizing:border-box;font:inherit;`;
        document.documentElement.append(editor);
        editor.focus();
        const close = (keep) => {
          const after = clean(editor.value, 1e4);
          editor.remove();
          editor = void 0;
          if (keep && after !== before) {
            hover.textContent = after;
            const selector = sel(hover);
            if (selector) textEdits.push({ selector, before, after });
            finishElements(hover);
          } else host.focus({ preventScroll: true });
        };
        editor.addEventListener("keydown", (event) => {
          if (event.key === "Enter" && !event.shiftKey) {
            event.preventDefault();
            close(true);
          } else if (event.key === "Escape") {
            event.preventDefault();
            close(false);
          }
        });
      };
      const areaPick = (s, e) => {
        const x = Math.min(s.x, e.x), y = Math.min(s.y, e.y), width = Math.abs(s.x - e.x), height = Math.abs(s.y - e.y), seen = /* @__PURE__ */ new Set(), elements = [];
        for (const dx of [0.17, 0.5, 0.83])
          for (const dy of [0.17, 0.5, 0.83]) {
            let n = under(x + width * dx, y + height * dy);
            while (n && /^(HTML|BODY)$/i.test(n.tagName)) n = null;
            while (n?.parentElement) {
              try {
                const st = getComputedStyle(n);
                if (["button", "a", "input", "select", "textarea"].includes(n.tagName.toLowerCase()) || !/^inline/.test(st.display))
                  break;
              } catch {
                break;
              }
              n = n.parentElement;
            }
            if (n && /^(HTML|BODY)$/i.test(n.tagName)) n = null;
            if (n && !seen.has(n) && elements.length < 8) {
              seen.add(n);
              const l = label(n);
              if (l) elements.push(l);
            }
          }
        return {
          type: "area",
          rect: { x: Math.round(x), y: Math.round(y), width: Math.round(width), height: Math.round(height) },
          elements
        };
      };
      const move = (e) => {
        stop(e);
        const moved = point2.x !== e.clientX || point2.y !== e.clientY;
        point2 = { x: e.clientX, y: e.clientY };
        if (down) {
          const x = Math.min(down.x, e.clientX), y = Math.min(down.y, e.clientY);
          area.style.cssText += `;display:block;left:${x}px;top:${y}px;width:${Math.abs(e.clientX - down.x)}px;height:${Math.abs(e.clientY - down.y)}px`;
        } else if (moved || !hover) paint(under(e.clientX, e.clientY));
      }, start = (e) => {
        stop(e);
        if (clickTimer) {
          clearTimeout(clickTimer);
          clickTimer = void 0;
        }
        if (!hover || point2.x !== e.clientX || point2.y !== e.clientY) paint(under(e.clientX, e.clientY));
        point2 = { x: e.clientX, y: e.clientY };
        down = { x: e.clientX, y: e.clientY };
        cover.setPointerCapture(e.pointerId);
      }, end = (e) => {
        stop(e);
        const s = down;
        down = null;
        area.style.display = "none";
        if (!s) return;
        if (Math.hypot(e.clientX - s.x, e.clientY - s.y) > 5)
          finish({
            url: location.href,
            title: clean(document.title, 200),
            viewport: { width: innerWidth, height: innerHeight },
            target: (() => {
              const dx = e.clientX - s.x, dy = e.clientY - s.y;
              if (e.altKey) return areaPick({ x: s.x - dx, y: s.y - dy }, { x: s.x + dx, y: s.y + dy });
              if (e.shiftKey) return Math.abs(dx) >= Math.abs(dy) ? areaPick(s, { x: e.clientX, y: s.y + (dy < 0 ? -1 : 1) }) : areaPick(s, { x: s.x + (dx < 0 ? -1 : 1), y: e.clientY });
              return areaPick(s, { x: e.clientX, y: e.clientY });
            })()
          });
        else if (edit?.mode === "area") {
          chip.textContent = "Drag to mark an area";
        } else if (hover) {
          if (e.altKey) return finish({ url: location.href, title: clean(document.title, 200), viewport: { width: innerWidth, height: innerHeight }, target: picked(hover), toChat: true });
          if (e.shiftKey) {
            const value = picked(hover);
            if (!selections.some((item) => item.selector === value.selector)) selections.push(value);
            chip.textContent = copy(`${selections.length} selected \xB7 Enter to continue`, `\u5DF2\u9009\u62E9 ${selections.length} \u4E2A \xB7 \u6309 Enter \u7EE7\u7EED`);
            return;
          }
          const pickedHover = hover;
          clickTimer = setTimeout(() => finishElements(pickedHover), 180);
        }
      }, wheel = (e) => {
        stop(e);
        const m = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? innerHeight : 1, top = e.deltaY * m, left = e.deltaX * m;
        let n = under(e.clientX, e.clientY);
        while (n) {
          try {
            const st = getComputedStyle(n);
            if (/(auto|scroll)/.test(st.overflowX + st.overflowY) && (n.scrollHeight > n.clientHeight || n.scrollWidth > n.clientWidth)) {
              n.scrollTop += top;
              n.scrollLeft += left;
              paint(under(point2.x, point2.y));
              return;
            }
          } catch {
          }
          n = n.parentElement;
        }
        window.scrollBy({ top, left });
        requestAnimationFrame(() => paint(under(point2.x, point2.y)));
      };
      for (const t of ["click", "dblclick", "contextmenu", "mousedown", "mouseup", "touchstart", "touchmove", "touchend"])
        cover.addEventListener(t, stop, true);
      cover.addEventListener("pointermove", move, true);
      cover.addEventListener("pointerdown", start, true);
      cover.addEventListener("pointerup", end, true);
      cover.addEventListener("dblclick", (event) => {
        stop(event);
        if (clickTimer) {
          clearTimeout(clickTimer);
          clickTimer = void 0;
        }
        editText();
      }, true);
      cover.addEventListener("wheel", wheel, { capture: true, passive: false });
      const keys = (e) => {
        if (editor && e.target === editor) return;
        if (e.key === "Escape") {
          stop(e);
          finish(null);
        } else if (e.key === "ArrowUp" && hover?.parentElement) {
          stop(e);
          paint(hover.parentElement);
        } else if (e.key === "ArrowDown" && hover) {
          stop(e);
          const p = under(point2.x, point2.y);
          if (p && hover.contains(p)) {
            let c = p;
            while (c.parentElement && c.parentElement !== hover) c = c.parentElement;
            if (c.parentElement === hover) paint(c);
          }
        } else if (e.key === "Enter" && selections.length) {
          stop(e);
          finishElements();
        }
      };
      window.addEventListener("keydown", keys, true);
      off = () => window.removeEventListener("keydown", keys, true);
      controller = { cancel: () => finish(null), mark, clear, pins: old?.pins };
      w[key] = controller;
      if (edit?.mode === "area") chip.textContent = copy("Drag to mark an area", "\u62D6\u52A8\u4EE5\u6807\u8BB0\u533A\u57DF");
      paint(under(point2.x, point2.y));
    });
  }

  // content.js
  if (!globalThis.__threadTermChromePicker) {
    globalThis.__threadTermChromePicker = true;
    const pins = [];
    let pending, sequence = 0;
    const paint = () => {
      const visible = pins.map(({ number, selector, rect, scroll }) => ({ number, target: { selector, rect: { ...rect, x: rect.x + scroll[0] - scrollX, y: rect.y + scroll[1] - scrollY } } }));
      pagePickerScript("mark", void 0, false, void 0, { pins: visible });
    };
    const view = () => [
      location.href,
      innerWidth,
      innerHeight,
      scrollX,
      scrollY,
      devicePixelRatio,
      visualViewport?.offsetLeft,
      visualViewport?.offsetTop,
      visualViewport?.scale
    ];
    chrome.runtime.onMessage.addListener((message, _sender, reply) => {
      if (message.type === "view") {
        reply(view());
        return;
      }
      if (message.type === "accepted" && pending?.token === message.token) {
        pins.push({ ...pending, number: ++sequence });
        if (pins.length > 32) pins.shift();
        pending = void 0;
        paint();
        reply(true);
        return;
      }
      if (message.type !== "pick") return;
      if (document.contentType === "application/pdf" || document.querySelector('embed[type="application/pdf"]')) {
        reply(false);
        return;
      }
      void (async () => {
        pagePickerScript("mark", void 0, false, void 0, { pins: [] });
        const pick = await pagePickerScript("pick", void 0, false, void 0, { zh: message.zh });
        if (!pick) {
          paint();
          return;
        }
        const styles = pick.target.styles || {};
        for (const element of [pick.target, ...pick.elements || []]) delete element.styles;
        const viewport = view();
        pending = { token: message.token, selector: pick.target.selector, rect: pick.target.rect, scroll: [scrollX, scrollY] };
        await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        try {
          await chrome.runtime.sendMessage({ type: "picked", token: message.token, pick, viewport, styles });
        } finally {
          paint();
        }
      })();
      reply(true);
    });
  }
})();
