(({tabId, documentGeneration, requestId, ink, fill, textColor}) => {
  if (window !== window.top || !window.chrome?.webview) return;
  const bridge = window.chrome.webview;
  const send = (type, id, payload = {}) => bridge.postMessage(JSON.stringify({
    type, tabId, documentGeneration, requestId: id, ...payload
  }));
  const host = document.createElement('threadterm-annotation-layer');
  host.style.cssText = 'position:fixed;inset:0;z-index:2147483647;pointer-events:none';
  const layer = host.attachShadow({mode:'closed'});
  const outline = document.createElement('div');
  outline.style.cssText = 'position:absolute;box-sizing:border-box;pointer-events:none;display:none';
  outline.style.border = '2px solid ' + ink;
  outline.style.backgroundColor = fill;
  layer.append(outline);
  const pinLayer = document.createElement('div');
  layer.append(pinLayer);

  const nodes = new Map();
  const refs = new WeakMap();
  let next = 0;
  let pins = [];
  let pinRequest = 0;
  let active = null;
  let drag = null;
  let area = null;
  let lastHover = null;
  let frame = 0;
  let hidden = false;
  let dismiss = false;
  let swallowedClick = false;

  const box = (x, y, width, height) => ({x, y, width, height});
  const fromRect = r => box(r.left, r.top, r.width, r.height);
  const rectFor = (a, b) => box(Math.min(a.x,b.x), Math.min(a.y,b.y),
    Math.abs(a.x-b.x), Math.abs(a.y-b.y));
  const place = (element, r) => Object.assign(element.style, {
    left: r.x + 'px', top: r.y + 'px', width: r.width + 'px', height: r.height + 'px'
  });
  const node = id => {
    const result = nodes.get(id)?.deref();
    return result?.isConnected ? result : null;
  };
  const remember = element => {
    if (!refs.has(element)) {
      const id = String(++next);
      refs.set(element, id);
      nodes.set(id, new WeakRef(element));
    }
    return refs.get(element);
  };
  const handleStyle = STYLE_INSPECTOR({node, send});
  const selector = element => {
    const parts = [];
    for (let el = element; el && parts.length < 5; el = el.parentElement) {
      if (el.id) { parts.unshift('#' + CSS.escape(el.id)); break; }
      const children = el.parentElement ? Array.from(el.parentElement.children) : [];
      const siblings = children.filter(other => other.localName === el.localName);
      parts.unshift(el.localName + (siblings.length > 1
        ? ':nth-of-type(' + (siblings.indexOf(el) + 1) + ')' : ''));
    }
    return parts.join(' > ').slice(0, 250);
  };
  const visible = r => r.x < innerWidth && r.y < innerHeight &&
    r.x + r.width > 0 && r.y + r.height > 0;
  const update = () => {
    frame = 0;
    for (const {pin, button} of pins) {
      const element = pin.nodeRef ? node(pin.nodeRef) : null;
      const r = pin.nodeRef ? (element && fromRect(element.getBoundingClientRect()))
        : box(pin.rect.x + pin.scrollX - scrollX, pin.rect.y + pin.scrollY - scrollY,
          pin.rect.width, pin.rect.height);
      const show = !hidden && r && visible(r);
      button.style.display = show ? 'block' : 'none';
      if (show) place(button, box(Math.min(Math.max(0,r.x), innerWidth-20),
        Math.min(Math.max(0,r.y-20),innerHeight-20), 20, 20));
    }
    const r = active?.mode === 'region' ? area
      : (active && lastHover?.isConnected ? fromRect(lastHover.getBoundingClientRect()) : null);
    outline.style.display = r && !hidden ? 'block' : 'none';
    if (r) place(outline, r);
  };
  const refresh = () => { if (!frame) frame = requestAnimationFrame(update); };
  const filter = event => event.composedPath().includes(host);
  const consume = event => { event.preventDefault(); event.stopImmediatePropagation(); };
  const settle = () => {
    active = null;
    drag = null;
    area = null;
    lastHover = null;
    refresh();
  };
  const picked = (element, bounds) => {
    if (!active || bounds.width <= 0 || bounds.height <= 0) return;
    const id = active.id;
    const kind = active.mode;
    settle();
    send('design.picked', id, {
      kind, nodeRef: element ? remember(element) : null,
      selector: element ? selector(element) : '',
      text: element ? (element.getAttribute('aria-label') ||
        element.textContent || element.localName).trim().slice(0, 500) : '',
      rect: bounds, viewport: {width:innerWidth,height:innerHeight}, scrollX, scrollY
    });
  };
  const move = event => {
    if (!active || filter(event)) return;
    if (drag) area = rectFor(drag, {x:event.clientX,y:event.clientY});
    if (active.mode === 'element' && event.target instanceof Element) lastHover = event.target;
    refresh();
  };
  const down = event => {
    if (event.button !== 0 || filter(event)) return;
    if (dismiss) {
      dismiss = false;
      send('design.cancelled', pinRequest);
      return;
    }
    if (active?.mode !== 'region') return;
    consume(event);
    drag = {x:event.clientX,y:event.clientY};
    area = rectFor(drag, drag);
    refresh();
  };
  const up = event => {
    if (!drag || event.button !== 0) return;
    consume(event);
    const r = rectFor(drag, {x:event.clientX,y:event.clientY});
    drag = null;
    swallowedClick = true;
    setTimeout(() => swallowedClick = false, 0);
    if (r.width >= 3 && r.height >= 3) picked(null, r);
  };
  const click = event => {
    if (filter(event)) return;
    if (swallowedClick || active?.mode === 'region') {
      consume(event);
    } else if (active?.mode === 'element' && event.target instanceof Element) {
      consume(event);
      picked(event.target, fromRect(event.target.getBoundingClientRect()));
    }
  };
  const keys = event => {
    if (event.isComposing || event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === 'Escape' && pinRequest) {
      consume(event);
      if (event.repeat) return;
      const id = active?.id ?? pinRequest;
      settle();
      dismiss = false;
      send('design.cancelled', id);
      return;
    }
    if (event.key === 'Tab' && pinRequest) {
      const items = [...document.querySelectorAll('a[href],button,input,select,textarea,[tabindex]'),
        ...pins.map(({button}) => button)]
        .filter(el => !el.disabled && el.tabIndex >= 0 && el.getClientRects().length);
      const current = layer.activeElement ?? document.activeElement;
      if (!items.length || (event.shiftKey ? current === items[0] : current === items.at(-1))) {
        consume(event);
        send('design.focusChrome', pinRequest, {backwards:event.shiftKey});
      }
      return;
    }
    if (!active || filter(event)) return;
    if (active.mode === 'element' && event.key === 'Enter' && document.activeElement instanceof Element) {
      consume(event);
      const element = document.activeElement;
      picked(element, fromRect(element.getBoundingClientRect()));
    } else if (active.mode === 'region') {
      const delta = {ArrowUp:[0,-8], ArrowDown:[0,8], ArrowLeft:[-8,0], ArrowRight:[8,0]}[event.key];
      if (!delta && event.key !== 'Enter') return;
      consume(event);
      area ??= box(Math.min(24,innerWidth), Math.min(24,innerHeight),
        Math.min(96,innerWidth), Math.min(64,innerHeight));
      if (delta) {
        const [dx,dy] = delta;
        const clamp = (n,min,max) => Math.min(Math.max(n,min),Math.max(min,max));
        if (event.shiftKey) {
          area.width = clamp(area.width+dx, 3, innerWidth-area.x);
          area.height = clamp(area.height+dy, 3, innerHeight-area.y);
        } else {
          area.x = clamp(area.x+dx, 0, innerWidth-area.width);
          area.y = clamp(area.y+dy, 0, innerHeight-area.height);
        }
        refresh();
      } else {
        picked(null, area);
      }
    }
  };

  const receive = ({data: command}) => {
    if (command?.tabId !== tabId || command.documentGeneration !== documentGeneration) return;
    const id = command.requestId;
    switch (command.type) {
      case 'design.start':
        settle();
        dismiss = false;
        active = {mode:command.mode, id};
        break;
      case 'design.stop':
        settle();
        dismiss = !!command.dismissOnPageClick;
        if (command.exit) {
          pinRequest = 0;
          pins = [];
          pinLayer.replaceChildren();
        }
        break;
      case 'design.setPins': {
        pinRequest = id;
        const missing = [];
        pins = command.pins.flatMap(pin => {
          if (pin.nodeRef && !node(pin.nodeRef)) { missing.push(pin.id); return []; }
          const button = document.createElement('button');
          button.type = 'button';
          button.textContent = pin.number;
          button.setAttribute('aria-label', command.noteLabel + ' ' + pin.number);
          button.style.cssText = 'position:absolute;pointer-events:auto;cursor:pointer;box-sizing:border-box;' +
            'border-radius:50%;border:0;padding:0;font:600 11px system-ui;line-height:20px;text-align:center';
          button.style.background = ink;
          button.style.color = textColor;
          button.onfocus = () => { button.style.outline = '2px solid ' + ink; button.style.outlineOffset = '2px'; };
          button.onblur = () => { button.style.outline = ''; };
          button.onclick = event => { consume(event); send('design.pinActivated', pinRequest, {id:pin.id}); };
          return [{pin,button}];
        });
        pinLayer.replaceChildren(...pins.map(({button}) => button));
        send('design.checkedNodes', id, {missing});
        break;
      }
      case 'design.captureVisibility':
        hidden = command.hidden;
        if (hidden) requestAnimationFrame(() => requestAnimationFrame(() => {
          if (hidden) send('design.captureVisibility', id);
        }));
        break;
      case 'design.inspect':
      case 'design.previewStyle':
      case 'design.revertStyles':
        handleStyle(command);
        break;
      case 'design.destroy':
        cleanup();
        return;
    }
    refresh();
  };
  const listeners = [
    ['pointermove',move], ['pointerdown',down], ['pointerup',up], ['click',click],
    ['keydown',keys], ['focusin',move], ['scroll',refresh], ['resize',refresh]
  ];
  const cleanup = () => {
    for (const [type,fn] of listeners) window.removeEventListener(type,fn,true);
    bridge.removeEventListener('message',receive);
    observer.disconnect();
    cancelAnimationFrame(frame);
    host.remove();
  };
  const observer = new MutationObserver(mutations => {
    if (mutations.some(change => change.target !== host)) refresh();
  });
  observer.observe(document.documentElement, {subtree:true, childList:true, attributes:true});
  for (const [type,fn] of listeners) window.addEventListener(type,fn,true);
  bridge.addEventListener('message',receive);
  document.documentElement.append(host);
  send('design.ready', requestId);
})
