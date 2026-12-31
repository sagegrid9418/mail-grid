import DOMPurify from 'dompurify';
import { Fragment } from 'react';
import { isTauriRuntime } from './bridge';

export type PreviewAsset = {
  url: string;
  kind: 'localhost' | 'cid';
  proxiedUrl: string;
};

export type EmailPreviewResult = {
  html: string;
  localAssets: PreviewAsset[];
  blockedAssets: string[];
};

function parts(text: string): { text: string; url?: string }[] {
  const result: { text: string; url?: string }[] = [];
  const pattern = /https?:\/\/[^\s<>"']+/gi;
  let last = 0;
  for (const match of text.matchAll(pattern)) {
    const start = match.index!;
    let url = match[0].replace(/[.,;!]+$/, '');
    while (url.endsWith(')') && (url.match(/\)/g)?.length || 0) > (url.match(/\(/g)?.length || 0)) {
      url = url.slice(0, -1);
    }
    try {
      if (!['http:', 'https:'].includes(new URL(url).protocol)) continue;
    } catch {
      continue;
    }
    result.push({ text: text.slice(last, start) }, { text: url, url });
    last = start + url.length;
  }
  result.push({ text: text.slice(last) });
  return result;
}

export function LinkedText({ text, onError }: { text: string; onError: (error: unknown) => void }) {
  return (
    <pre>
      {parts(text).map((part, index) =>
        part.url ? (
          <a
            key={index}
            href={part.url}
            onClick={(event) => {
              event.preventDefault();
              void window.mailgrid.openExternal(part.url!).catch(onError);
            }}
          >
            {part.text}
          </a>
        ) : (
          <Fragment key={index}>{part.text}</Fragment>
        ),
      )}
    </pre>
  );
}

function isLocalMachineImageUrl(raw: string): string | null {
  const normalized = raw.trim().replace('localhost::', 'localhost:').replace('127.0.0.1::', '127.0.0.1:');
  try {
    const parsed = new URL(normalized);
    if (!['http:', 'https:'].includes(parsed.protocol)) return null;
    const host = parsed.hostname.toLowerCase();
    if (
      host === 'localhost' ||
      host === '127.0.0.1' ||
      host === '::1' ||
      host === '[::1]' ||
      host.endsWith('.localhost') ||
      host.endsWith('.test') ||
      host.endsWith('.local')
    ) {
      return parsed.href;
    }
  } catch {
    return null;
  }
  return null;
}

const INSPECTOR_IFRAME_SCRIPT = `
(function(){
  let picker = false, selectedId = null, seq = 1;
  const map = new Map();
  const root = document.body;
  const mkBox = (bg, border, z) => {
    const d = document.createElement('div');
    d.setAttribute('data-mg-inspector', '1');
    d.style.cssText = 'position:fixed;pointer-events:none;display:none;z-index:'+z+';background:'+bg+';'+(border?'border:'+border+';':'')+'box-sizing:border-box;transition:all 70ms ease-out;';
    document.documentElement.appendChild(d);
    return d;
  };
  const om = mkBox('rgba(246,178,107,0.32)','1px dashed rgba(246,178,107,0.9)',2147483640);
  const ob = mkBox('rgba(255,229,153,0.34)','',2147483641);
  const op = mkBox('rgba(147,196,125,0.32)','',2147483642);
  const oc = mkBox('rgba(111,168,220,0.38)','1.5px solid rgba(59,130,246,0.95)',2147483643);
  const tip = document.createElement('div');
  tip.setAttribute('data-mg-inspector','1');
  tip.style.cssText = 'position:fixed;pointer-events:none;display:none;z-index:2147483645;background:#161e2e;color:#f1f5f9;border:1px solid #384661;border-radius:7px;padding:4px 9px;font:11px/1.35 ui-monospace,SFMono-Regular,Menlo,monospace;white-space:nowrap;box-shadow:0 10px 26px rgba(0,0,0,0.5);';
  document.documentElement.appendChild(tip);

  function assignIds(el) {
    if (!el || el.nodeType !== 1 || el.hasAttribute('data-mg-inspector')) return null;
    let id = el.getAttribute('data-mg-id');
    if (!id) { id = 'n' + (seq++); el.setAttribute('data-mg-id', id); }
    map.set(id, el);
    const attrs = {};
    for (const a of el.attributes) {
      if (a.name !== 'data-mg-id') attrs[a.name] = a.value;
    }
    const children = [];
    for (const c of el.children) {
      const node = assignIds(c);
      if (node) children.push(node);
    }
    let textPreview = '';
    if (children.length === 0) {
      const raw = (el.textContent || '').replace(/\\s+/g, ' ').trim();
      textPreview = raw.length > 64 ? raw.slice(0, 64) + '…' : raw;
    }
    return { id, tag: el.tagName.toLowerCase(), attrs, textPreview, children };
  }

  function buildPath(el) {
    const out = [];
    let cur = el;
    while (cur && cur.nodeType === 1 && cur !== document.documentElement) {
      const id = cur.getAttribute('data-mg-id');
      if (id) {
        const cls = typeof cur.className === 'string' && cur.className.trim()
          ? '.' + cur.className.trim().split(/\\s+/).slice(0, 2).join('.')
          : '';
        const idAttr = cur.id ? '#' + cur.id : '';
        out.unshift({ id, label: cur.tagName.toLowerCase() + idAttr + cls });
      }
      cur = cur.parentElement;
    }
    return out;
  }

  function parseInlineEntries(el) {
    const entries = [];
    const st = el.style;
    for (let i = 0; i < st.length; i++) {
      const prop = st[i];
      entries.push([prop, st.getPropertyValue(prop)]);
    }
    return entries;
  }

  function describeNode(id) {
    const el = map.get(id);
    if (!el) return null;
    const cs = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    return {
      id,
      tag: el.tagName.toLowerCase(),
      className: typeof el.className === 'string' ? el.className : '',
      inlineStyle: el.getAttribute('style') || '',
      inlineEntries: parseInlineEntries(el),
      outerHTML: el.outerHTML.replace(/\\sdata-mg-id="[^"]*"/g, ''),
      path: buildPath(el),
      box: {
        width: Math.round(rect.width), height: Math.round(rect.height),
        mt: Math.round(parseFloat(cs.marginTop)||0), mr: Math.round(parseFloat(cs.marginRight)||0),
        mb: Math.round(parseFloat(cs.marginBottom)||0), ml: Math.round(parseFloat(cs.marginLeft)||0),
        bt: Math.round(parseFloat(cs.borderTopWidth)||0), br: Math.round(parseFloat(cs.borderRightWidth)||0),
        bb: Math.round(parseFloat(cs.borderBottomWidth)||0), bl: Math.round(parseFloat(cs.borderLeftWidth)||0),
        pt: Math.round(parseFloat(cs.paddingTop)||0), pr: Math.round(parseFloat(cs.paddingRight)||0),
        pb: Math.round(parseFloat(cs.paddingBottom)||0), pl: Math.round(parseFloat(cs.paddingLeft)||0),
      },
      computed: {
        display: cs.display, position: cs.position, color: cs.color, backgroundColor: cs.backgroundColor,
        fontFamily: cs.fontFamily, fontSize: cs.fontSize, fontWeight: cs.fontWeight,
        lineHeight: cs.lineHeight, padding: cs.padding, margin: cs.margin, borderRadius: cs.borderRadius,
        width: cs.width, height: cs.height
      }
    };
  }

  function clearHighlight() {
    om.style.display = ob.style.display = op.style.display = oc.style.display = tip.style.display = 'none';
  }

  function highlight(id) {
    const el = map.get(id);
    if (!el) { clearHighlight(); return; }
    const r = el.getBoundingClientRect(), cs = getComputedStyle(el);
    const mt=parseFloat(cs.marginTop)||0, mr=parseFloat(cs.marginRight)||0, mb=parseFloat(cs.marginBottom)||0, ml=parseFloat(cs.marginLeft)||0;
    const bt=parseFloat(cs.borderTopWidth)||0, br=parseFloat(cs.borderRightWidth)||0, bb=parseFloat(cs.borderBottomWidth)||0, bl=parseFloat(cs.borderLeftWidth)||0;
    const pt=parseFloat(cs.paddingTop)||0, pr=parseFloat(cs.paddingRight)||0, pb=parseFloat(cs.paddingBottom)||0, pl=parseFloat(cs.paddingLeft)||0;
    om.style.display = ob.style.display = op.style.display = oc.style.display = tip.style.display = 'block';
    om.style.top=(r.top-mt)+'px'; om.style.left=(r.left-ml)+'px'; om.style.width=(r.width+ml+mr)+'px'; om.style.height=(r.height+mt+mb)+'px';
    ob.style.top=r.top+'px'; ob.style.left=r.left+'px'; ob.style.width=r.width+'px'; ob.style.height=r.height+'px';
    op.style.top=(r.top+bt)+'px'; op.style.left=(r.left+bl)+'px'; op.style.width=Math.max(0,r.width-bl-br)+'px'; op.style.height=Math.max(0,r.height-bt-bb)+'px';
    oc.style.top=(r.top+bt+pt)+'px'; oc.style.left=(r.left+bl+pl)+'px'; oc.style.width=Math.max(0,r.width-bl-br-pl-pr)+'px'; oc.style.height=Math.max(0,r.height-bt-bb-pt-pb)+'px';
    const cls = typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\\s+/).slice(0,2).join('.') : '';
    const idAttr = el.id ? '#' + el.id : '';
    tip.textContent = el.tagName.toLowerCase() + idAttr + cls + '  |  ' + Math.round(r.width) + ' × ' + Math.round(r.height);
    const tipTop = r.top - mt - 28;
    tip.style.top = (tipTop > 4 ? tipTop : Math.min(window.innerHeight - 28, r.bottom + mb + 6)) + 'px';
    tip.style.left = Math.max(4, Math.min(r.left, window.innerWidth - 240)) + 'px';
  }

  function ensureTree() {
    if (map.size === 0) assignIds(root);
  }

  function sendTree(targetId) {
    const prevSelected = targetId || selectedId;
    map.clear();
    const tree = assignIds(root);
    const firstId = tree?.children?.[0]?.id || tree?.id || null;
    selectedId = prevSelected && map.has(prevSelected) ? prevSelected : firstId;
    if (selectedId && targetId) highlight(selectedId);
    parent.postMessage({ type: 'mg-inspector-tree', tree, selected: selectedId ? describeNode(selectedId) : null }, '*');
  }

  document.addEventListener('mouseover', (e) => {
    if (!picker) return;
    ensureTree();
    const el = e.target && e.target.closest ? e.target.closest('[data-mg-id]') : null;
    if (!el || el.hasAttribute('data-mg-inspector')) return;
    highlight(el.getAttribute('data-mg-id'));
  }, true);

  document.addEventListener('mouseleave', () => {
    if (!picker) clearHighlight();
  });

  document.addEventListener('click', (e) => {
    parent.postMessage({ type: 'mg-iframe-click' }, '*');
    if (!picker) return;
    ensureTree();
    const el = e.target && e.target.closest ? e.target.closest('[data-mg-id]') : null;
    if (!el || el.hasAttribute('data-mg-inspector')) return;
    e.preventDefault(); e.stopPropagation();
    selectedId = el.getAttribute('data-mg-id');
    picker = false;
    highlight(selectedId);
    parent.postMessage({ type: 'mg-inspector-selected', node: describeNode(selectedId), picker: false }, '*');
  }, true);

  document.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    ensureTree();
    let el = e.target && e.target.nodeType === 1 ? e.target : e.target?.parentElement;
    if (!el || el.hasAttribute('data-mg-inspector')) el = root;
    const node = el.closest('[data-mg-id]') || root;
    const nodeId = node.getAttribute('data-mg-id') || 'n1';
    const anchor = node.closest('a[href]');
    const img = node.tagName === 'IMG' ? node : null;
    parent.postMessage({
      type: 'mg-context-menu',
      nodeId,
      tag: node.tagName.toLowerCase(),
      outerHTML: node.outerHTML.replace(/\\sdata-mg-id="[^"]*"/g, ''),
      text: (node.innerText || node.textContent || '').trim().slice(0, 1000),
      href: anchor ? anchor.getAttribute('href') || '' : '',
      imgSrc: img ? img.getAttribute('src') || '' : '',
      clientX: e.clientX,
      clientY: e.clientY,
    }, '*');
  }, true);

  window.addEventListener('scroll', () => {
    if (selectedId && om.style.display === 'block') highlight(selectedId);
  }, true);

  window.addEventListener('message', (e) => {
    const m = e.data || {};
    if (m.type === 'mg-inspector-request-tree') sendTree(m.selectId || null);
    if (m.type === 'mg-inspector-clear') clearHighlight();
    if (m.type === 'mg-inspector-highlight') { ensureTree(); highlight(m.id); }
    if (m.type === 'mg-inspector-select') {
      ensureTree();
      selectedId = m.id;
      const el = map.get(m.id);
      if (el && m.scroll) el.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
      highlight(m.id);
      parent.postMessage({ type: 'mg-inspector-selected', node: describeNode(m.id) }, '*');
    }
    if (m.type === 'mg-inspector-picker') {
      picker = !!m.enabled;
      if (!picker) clearHighlight();
    }
    if (m.type === 'mg-inspector-style' && m.id && m.prop) {
      ensureTree();
      const el = map.get(m.id);
      if (el) {
        if (!m.value || !String(m.value).trim()) el.style.removeProperty(m.prop);
        else el.style.setProperty(m.prop, String(m.value).trim());
        highlight(m.id);
        parent.postMessage({ type: 'mg-inspector-selected', node: describeNode(m.id) }, '*');
      }
    }
  });

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', () => assignIds(root));
  else setTimeout(() => assignIds(root), 20);
})();
`;

export function messagePreview(
  html: string,
  text: string,
  dark = false,
  context?: { account: string; folder: string; uid: number; inspectMode?: boolean },
): EmailPreviewResult | null {
  if (html?.trim()) return safeHTMLWithMeta(html, dark, context);
  if (!text?.trim()) return null;
  const content = document.createElement('div');
  content.style.whiteSpace = 'pre-wrap';
  content.textContent = text;
  return safeHTMLWithMeta(content.outerHTML, dark, context);
}

export function messagePreviewHTML(html: string, text: string, dark = false) {
  return messagePreview(html, text, dark)?.html ?? null;
}

export function safeHTML(input: string, dark = false) {
  return safeHTMLWithMeta(input, dark).html;
}

export function safeHTMLWithMeta(
  input: string,
  dark = false,
  context?: { account: string; folder: string; uid: number; inspectMode?: boolean },
): EmailPreviewResult {
  const localAssets: PreviewAsset[] = [];
  const blockedAssets: string[] = [];

  const clean = DOMPurify.sanitize(input, {
    RETURN_DOM: true,
    WHOLE_DOCUMENT: true,
    USE_PROFILES: { html: true },
    FORBID_TAGS: ['script', 'iframe', 'object', 'embed', 'form', 'input', 'button', 'meta', 'base', 'link'],
    FORBID_ATTR: ['srcset', 'action', 'formaction', 'target', 'download', 'ping'],
  }) as HTMLElement;

  const useTauriProxy = isTauriRuntime();

  for (const element of clean.querySelectorAll('[src]')) {
    const source = (element.getAttribute('src') || '').trim();
    if (element.tagName !== 'IMG') {
      element.removeAttribute('src');
      continue;
    }
    if (/^data:image\/(?:png|jpeg|gif|webp|avif);base64,[a-z0-9+/=\s]+$/i.test(source)) {
      continue;
    }
    if (/^cid:/i.test(source) && context) {
      const cidVal = source.slice(4);
      const proxiedUrl = `mailgrid-asset://localhost/cid?account=${encodeURIComponent(context.account)}&folder=${encodeURIComponent(context.folder)}&uid=${context.uid}&cid=${encodeURIComponent(cidVal)}`;
      if (useTauriProxy) element.setAttribute('src', proxiedUrl);
      else element.removeAttribute('src');
      localAssets.push({ url: source, kind: 'cid', proxiedUrl });
      continue;
    }
    const localHref = isLocalMachineImageUrl(source);
    if (localHref) {
      const proxiedUrl = useTauriProxy
        ? `mailgrid-asset://localhost/local?url=${encodeURIComponent(localHref)}`
        : localHref;
      element.setAttribute('src', proxiedUrl);
      localAssets.push({ url: localHref, kind: 'localhost', proxiedUrl });
      continue;
    }
    if (source) blockedAssets.push(source);
    element.removeAttribute('src');
  }

  const body = clean.querySelector('body') || clean;
  const doc = clean.ownerDocument!;
  const walker = doc.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  while (walker.nextNode()) {
    if (!walker.currentNode.parentElement?.closest('a,style,pre,code')) {
      texts.push(walker.currentNode as Text);
    }
  }
  for (const text of texts) {
    const fragments = parts(text.data);
    if (!fragments.some((part) => part.url)) continue;
    const fragment = doc.createDocumentFragment();
    for (const part of fragments) {
      if (part.url) {
        const link = doc.createElement('a');
        link.href = part.url;
        link.textContent = part.text;
        fragment.append(link);
      } else {
        fragment.append(doc.createTextNode(part.text));
      }
    }
    text.replaceWith(fragment);
  }
  for (const link of body.querySelectorAll('a[href],area[href]')) {
    const href = link.getAttribute('href') || '';
    if (href.startsWith('#')) continue;
    try {
      const url = new URL(href.startsWith('//') ? 'https:' + href : href);
      if (!['http:', 'https:'].includes(url.protocol)) throw new Error();
      link.setAttribute('href', url.href);
      link.setAttribute('target', '_blank');
      link.setAttribute('rel', 'noreferrer noopener');
      link.setAttribute('title', url.href);
    } catch {
      link.removeAttribute('href');
    }
  }

  const head = clean.querySelector('head') || doc.createElement('head');
  if (!head.parentNode) clean.prepend(head);
  const policy = doc.createElement('meta');
  policy.httpEquiv = 'Content-Security-Policy';
  const imgSources = useTauriProxy
    ? 'data: mailgrid-asset:'
    : 'data: http://localhost:* https://localhost:* http://127.0.0.1:* https://127.0.0.1:*';
  const scriptPolicy = context?.inspectMode ? " script-src 'unsafe-inline';" : '';
  policy.content = `default-src 'none';${scriptPolicy} style-src 'unsafe-inline'; img-src ${imgSources}; form-action 'none';`;

  const base = doc.createElement('style');
  base.textContent = `html,body{user-select:none;-webkit-user-select:none}html{color:${dark ? '#dbe4f2' : '#273448'};background:${dark ? '#111827' : '#fff'};color-scheme:${dark ? 'dark' : 'light'};font:14px system-ui,sans-serif}body{padding:24px;margin:0;overflow-wrap:anywhere}img{max-width:100%;height:auto}a{color:${dark ? '#99b8ff' : '#3150c9'};text-decoration:underline}`;
  head.prepend(base);
  head.prepend(policy);

  if (context?.inspectMode) {
    const script = doc.createElement('script');
    script.textContent = INSPECTOR_IFRAME_SCRIPT;
    body.append(script);
  }

  return {
    html: '<!doctype html>' + clean.outerHTML,
    localAssets,
    blockedAssets,
  };
}
