const target = document.getElementById('render-target');
let mermaidModule;
const MAX_MERMAID_SOURCE = 64 * 1024;
const CSS_PROPERTIES = new Set([
  'fill', 'stroke', 'stroke-width', 'stroke-dasharray', 'stroke-linecap', 'stroke-linejoin',
  'opacity', 'fill-opacity', 'stroke-opacity', 'color', 'font-family', 'font-size', 'font-weight',
  'font-style', 'text-anchor', 'dominant-baseline', 'text-decoration', 'visibility', 'display',
]);
const CSS_PROPERTY_PREFIXES = ['marker-'];
const CSS_FUNCTIONS = new Set(['rgb', 'rgba', 'hsl', 'hsla', 'var']);

function respond(message) {
  window.chrome.webview.postMessage(message);
}

function cssColour(value) {
  if (typeof value === 'string' && /^[#(),.% a-zA-Z0-9-]+$/.test(value)) return value;
  throw new Error('Invalid renderer palette');
}

function sanitizeCssValue(value) {
  const text = value.trim();
  if (!text || /[{}\\<]/.test(text)) return '';
  const stripped = text.replace(/url\(\s*(['"]?)#[^)'\"]*\1\s*\)/gi, ' ');
  if (/url\s*\(/i.test(stripped)) return '';
  for (const match of stripped.matchAll(/([a-zA-Z-]+)\s*\(/g)) {
    if (!CSS_FUNCTIONS.has(match[1].toLowerCase())) return '';
  }
  return text;
}

function sanitizeDeclarationText(value) {
  const kept = [];
  for (const part of value.replace(/\/\*[\s\S]*?\*\//g, '').split(';')) {
    const colon = part.indexOf(':');
    if (colon <= 0) continue;
    const property = part.slice(0, colon).trim().toLowerCase();
    const declaration = sanitizeCssValue(part.slice(colon + 1));
    if (declaration && (CSS_PROPERTIES.has(property) || CSS_PROPERTY_PREFIXES.some(prefix => property.startsWith(prefix)))) {
      kept.push(`${property}: ${declaration}`);
    }
  }
  return kept.join('; ');
}

function isScopedSelector(selector, scope) {
  const text = selector.trim();
  if (!text || !scope) return false;
  const compounds = text.replace(/\[[^\]]*\]/g, '[]').replace(/\([^()]*\)/g, '()');
  if (/[~+]/.test(compounds) || /:has\s*\(/i.test(text)) return false;
  return text.startsWith(scope) && !/[\w-]/.test(text[scope.length] || '');
}

function sanitizeCssText(css, scope) {
  try {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(css);
    return [...sheet.cssRules]
      .filter(rule => rule instanceof CSSStyleRule)
      .filter(rule => rule.selectorText.split(',').map(item => item.trim()).every(item => isScopedSelector(item, scope)))
      .map(rule => {
        const declarations = sanitizeDeclarationText(rule.style.cssText);
        return declarations ? `${rule.selectorText} { ${declarations} }` : '';
      })
      .filter(Boolean)
      .join('\n');
  } catch {
    return '';
  }
}

function safeMermaidSvg(svg, scope) {
  const safe = window.DOMPurify.sanitize(svg, {
    USE_PROFILES: { svg: true, svgFilters: true },
    FORBID_TAGS: ['foreignObject', 'image', 'a', 'animate', 'set'],
    FORBID_ATTR: ['href', 'xlink:href', 'src'],
  });
  const holder = document.createElement('div');
  holder.innerHTML = safe;
  for (const element of holder.querySelectorAll('*')) {
    for (const attribute of [...element.attributes]) {
      if (attribute.name === 'style') {
        const clean = sanitizeDeclarationText(attribute.value);
        if (clean) element.setAttribute('style', clean); else element.removeAttribute('style');
      } else if (/url\(\s*['"]?(?!#)/i.test(attribute.value)) {
        element.removeAttribute(attribute.name);
      }
    }
  }
  for (const style of holder.querySelectorAll('style')) {
    const clean = sanitizeCssText(style.textContent || '', `#${scope}`);
    if (clean) style.textContent = clean; else style.remove();
  }
  return holder.innerHTML;
}

function stripMermaidDirectives(source) {
  return source
    .replace(/%%\{[\s\S]*?\}%%[ \t]*\r?\n?/g, '')
    .replace(/^\uFEFF?\s*---\r?\n[\s\S]*?\r?\n---[ \t]*(?:\r?\n|$)/, '')
    .replace(/^\s*click\s+.*$/gim, '');
}

function setTheme(request) {
  const colours = request.colors || {};
  const root = document.documentElement.style;
  root.setProperty('--soft', cssColour(colours.soft));
  root.setProperty('--text', cssColour(colours.text));
  root.setProperty('--border', cssColour(colours.border));
  root.setProperty('--muted', cssColour(colours.muted));
  root.setProperty('--surface', cssColour(colours.surface));
  root.setProperty('--chat-font', typeof request.font === 'string' ? request.font : 'system-ui, sans-serif');
  root.fontSize = `${request.fontSize}px`;
}

async function nextPaint() {
  await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
}

function geometry(element) {
  const rect = element.getBoundingClientRect();
  return {
    x: Math.max(0, Math.floor(rect.left)), y: Math.max(0, Math.floor(rect.top)),
    width: Math.max(1, Math.ceil(rect.width)), height: Math.max(1, Math.ceil(rect.height)),
    viewportWidth: innerWidth, viewportHeight: innerHeight,
  };
}

async function renderMath(request) {
  const element = document.createElement('div');
  element.className = 'math';
  target.replaceChildren(element);
  element.innerHTML = window.DOMPurify.sanitize(window.katex.renderToString(request.source, {
    displayMode: request.kind === 'displayMath', throwOnError: true, trust: false,
    strict: 'error', maxExpand: 1000, maxSize: 20,
  }));
  const baseline = document.createElement('span');
  baseline.className = 'baseline';
  (element.querySelector('.katex-display') || element).append(baseline);
  await document.fonts.ready;
  await nextPaint();
  return mathGeometry(element);
}

function mathGeometry(element) {
  const baseline = element.querySelector('.baseline');
  const rect = geometry(element);
  const depth = Math.max(0, Math.min(rect.height, rect.y + rect.height - baseline.getBoundingClientRect().top));
  return { ...rect, depth };
}

async function renderMermaid(request) {
  if (request.source.length > MAX_MERMAID_SOURCE) throw new Error('图表不能超过 64 KiB。');
  const { default: mermaid } = await (mermaidModule ??= import('./vendor/mermaid/mermaid.esm.min.mjs'));
  const id = `ttmermaid${request.id.replace(/[^a-zA-Z0-9]/g, '')}`;
  mermaid.initialize({
    startOnLoad: false, securityLevel: 'strict', suppressErrorRendering: true, theme: 'base',
    fontFamily: getComputedStyle(document.documentElement).fontFamily, htmlLabels: false,
    flowchart: { htmlLabels: false },
    themeVariables: {
      primaryColor: getComputedStyle(document.documentElement).getPropertyValue('--soft'),
      primaryTextColor: getComputedStyle(document.documentElement).getPropertyValue('--text'),
      primaryBorderColor: getComputedStyle(document.documentElement).getPropertyValue('--border'),
      lineColor: getComputedStyle(document.documentElement).getPropertyValue('--muted'),
      background: getComputedStyle(document.documentElement).getPropertyValue('--surface'),
    },
  });
  const result = await mermaid.render(id, stripMermaidDirectives(request.source));
  const element = document.createElement('div');
  element.className = 'mermaid';
  element.innerHTML = safeMermaidSvg(result.svg, id);
  target.replaceChildren(element);
  const svg = element.querySelector('svg');
  const box = svg?.viewBox.baseVal;
  if (!box?.width || !box.height) throw new Error('Missing diagram dimensions');
  svg.setAttribute('width', String(box.width));
  svg.setAttribute('height', String(box.height));
  const foreignObjects = (result.svg.match(/<foreignObject\b/gi) || []).length;
  const overflowingLabels = [...svg.querySelectorAll('g.node')].filter(node => {
    const label = node.querySelector('.label');
    const shape = [...node.children].find(child => child.matches('rect, polygon, circle, ellipse, path'));
    if (!label || !shape) return false;
    const a = label.getBoundingClientRect(), b = shape.getBoundingClientRect();
    return a.width > b.width + 1 || a.height > b.height + 1;
  }).length;
  return { width: box.width, height: box.height, depth: 0, svg: element.innerHTML, foreignObjects, overflowingLabels };
}

async function render(request) {
  if (!request || typeof request.id !== 'string' || typeof request.source !== 'string') throw new Error('无效的渲染请求。');
  if (!['inlineMath', 'displayMath', 'mermaid'].includes(request.kind)) throw new Error('不支持的渲染类型。');
  setTheme(request);
  return request.kind === 'mermaid' ? renderMermaid(request) : renderMath(request);
}

window.chrome.webview.addEventListener('message', async event => {
  const request = event.data;
  try {
    if (request?.phase === 'capture') {
      await nextPaint();
      respond({ id: request.id, ok: true, ...mathGeometry(target.firstElementChild) });
      return;
    }
    respond({ id: request && request.id, ok: true, ...(await render(request)) });
  } catch (error) {
    target.replaceChildren();
    respond({ id: request && request.id, ok: false, error: error instanceof Error ? error.message : String(error) });
  }
});

respond({ ready: true });
