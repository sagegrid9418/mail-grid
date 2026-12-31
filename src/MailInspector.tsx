import { useEffect, useRef, useState } from 'react';
import { Check, Copy, MousePointerClick, Plus, X } from 'lucide-react';
import type { PreviewAsset } from './EmailContent';

export type InspectorTreeNode = {
  id: string;
  tag: string;
  attrs: Record<string, string>;
  textPreview?: string;
  children: InspectorTreeNode[];
};

export type InspectedNodeDetail = {
  id: string;
  tag: string;
  className: string;
  inlineStyle: string;
  inlineEntries?: [string, string][];
  outerHTML: string;
  path?: { id: string; label: string }[];
  box: {
    width: number;
    height: number;
    mt: number;
    mr: number;
    mb: number;
    ml: number;
    bt?: number;
    br?: number;
    bb?: number;
    bl?: number;
    pt: number;
    pr: number;
    pb: number;
    pl: number;
  };
  computed: Record<string, string>;
};

export function MailInspector({
  iframeRef,
  initialNodeId,
  localAssets,
  blockedAssets,
  onClose,
}: {
  iframeRef: React.RefObject<HTMLIFrameElement | null>;
  initialNodeId?: string | null;
  localAssets: PreviewAsset[];
  blockedAssets: string[];
  onClose: () => void;
}) {
  const [tree, setTree] = useState<InspectorTreeNode | null>(null);
  const [selected, setSelected] = useState<InspectedNodeDetail | null>(null);
  const [tab, setTab] = useState<'styles' | 'computed' | 'assets'>('styles');
  const [picker, setPicker] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [copied, setCopied] = useState(false);
  const [newProp, setNewProp] = useState('');
  const [newVal, setNewVal] = useState('');
  const treeRef = useRef<HTMLDivElement>(null);

  const postToIframe = (payload: Record<string, unknown>) => {
    iframeRef.current?.contentWindow?.postMessage(payload, '*');
  };

  useEffect(() => {
    const onMsg = (event: MessageEvent) => {
      if (event.source !== iframeRef.current?.contentWindow) return;
      const msg = event.data as {
        type?: string;
        tree?: InspectorTreeNode;
        selected?: InspectedNodeDetail | null;
        node?: InspectedNodeDetail | null;
        picker?: boolean;
      };
      if (msg?.type === 'mg-inspector-tree') {
        setTree(msg.tree || null);
        if (msg.selected) setSelected(msg.selected);
      } else if (msg?.type === 'mg-inspector-selected') {
        if (msg.node) {
          setSelected(msg.node);
          // Auto-expand all ancestors in Elements tree (browser DevTools behavior)
          if (msg.node.path?.length) {
            const ancestorIds = new Set(msg.node.path.map((p) => p.id));
            setCollapsed((prev) => {
              const next = new Set(prev);
              ancestorIds.forEach((id) => next.delete(id));
              return next;
            });
          }
        }
        if (typeof msg.picker === 'boolean') setPicker(msg.picker);
      }
    };
    window.addEventListener('message', onMsg);
    return () => window.removeEventListener('message', onMsg);
  }, [iframeRef]);

  // Request live DOM tree on open or when right-click Inspect targets a specific node
  useEffect(() => {
    const req = () =>
      postToIframe({
        type: 'mg-inspector-request-tree',
        selectId: initialNodeId || null,
      });
    req();
    const t = setTimeout(req, 120);
    return () => {
      clearTimeout(t);
    };
  }, [initialNodeId]);

  // Clear highlight overlay cleanly when closing inspector
  useEffect(() => {
    return () => {
      postToIframe({ type: 'mg-inspector-picker', enabled: false });
      postToIframe({ type: 'mg-inspector-clear' });
    };
  }, []);

  // Scroll selected DOM row into view in the Elements tree
  useEffect(() => {
    if (!selected?.id) return;
    const row = treeRef.current?.querySelector<HTMLElement>(`[data-tree-id="${selected.id}"]`);
    row?.scrollIntoView({ block: 'nearest' });
  }, [selected?.id, tree]);

  const togglePicker = () => {
    const next = !picker;
    setPicker(next);
    postToIframe({ type: 'mg-inspector-picker', enabled: next });
  };

  const toggleCollapse = (id: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const renderTree = (node: InspectorTreeNode, depth = 0): React.ReactNode => {
    const hasChildren = node.children.length > 0;
    const isCollapsed = collapsed.has(node.id);
    const isSelected = selected?.id === node.id;
    const attrPairs = Object.entries(node.attrs).slice(0, 3);
    return (
      <div key={node.id}>
        <div
          data-tree-id={node.id}
          className={`dt-tree-row ${isSelected ? 'selected' : ''}`}
          style={{ paddingLeft: 10 + depth * 14 }}
          onMouseEnter={() => postToIframe({ type: 'mg-inspector-highlight', id: node.id })}
          onMouseLeave={() => {
            if (selected?.id) postToIframe({ type: 'mg-inspector-highlight', id: selected.id });
            else postToIframe({ type: 'mg-inspector-clear' });
          }}
          onClick={() => postToIframe({ type: 'mg-inspector-select', id: node.id, scroll: true })}
        >
          {hasChildren ? (
            <button
              type="button"
              className="dt-twist"
              onClick={(e) => {
                e.stopPropagation();
                toggleCollapse(node.id);
              }}
            >
              {isCollapsed ? '▸' : '▾'}
            </button>
          ) : (
            <span className="dt-twist" />
          )}
          <span className="dt-node-code">
            &lt;<span className="dt-tag">{node.tag}</span>
            {attrPairs.map(([k, v]) => (
              <span key={k}>
                {' '}
                <span className="dt-attr">{k}</span>=
                <span className="dt-val">&quot;{v.length > 42 ? v.slice(0, 42) + '…' : v}&quot;</span>
              </span>
            ))}
            &gt;
            {!hasChildren && node.textPreview && (
              <>
                <span className="dt-text">{node.textPreview}</span>
                &lt;/<span className="dt-tag">{node.tag}</span>&gt;
              </>
            )}
            {hasChildren && isCollapsed && (
              <>
                <span className="dt-ellipsis">…</span>
                &lt;/<span className="dt-tag">{node.tag}</span>&gt;
              </>
            )}
          </span>
        </div>
        {hasChildren && !isCollapsed && node.children.map((c) => renderTree(c, depth + 1))}
        {hasChildren && !isCollapsed && (
          <div className="dt-tree-close" style={{ paddingLeft: 24 + depth * 14 }}>
            &lt;/<span className="dt-tag">{node.tag}</span>&gt;
          </div>
        )}
      </div>
    );
  };

  const copyOuter = async () => {
    if (!selected?.outerHTML) return;
    await window.mailgrid.copy(selected.outerHTML, 'Element HTML');
    setCopied(true);
    setTimeout(() => setCopied(false), 1600);
  };

  const addCustomStyle = () => {
    const p = newProp.trim();
    const v = newVal.trim();
    if (!selected || !p || !v) return;
    postToIframe({ type: 'mg-inspector-style', id: selected.id, prop: p, value: v });
    setNewProp('');
    setNewVal('');
  };

  // Combine actual inline style declarations + common layout/type controls without duplicates
  const editableProps: [string, string][] = (() => {
    if (!selected) return [];
    const seen = new Set<string>();
    const list: [string, string][] = [];
    for (const [prop, val] of selected.inlineEntries || []) {
      seen.add(prop.toLowerCase());
      list.push([prop, val]);
    }
    const defaults: [string, string][] = [
      ['font-size', selected.computed.fontSize || ''],
      ['color', selected.computed.color || ''],
      ['background-color', selected.computed.backgroundColor || ''],
      ['padding', selected.computed.padding || ''],
      ['margin', selected.computed.margin || ''],
      ['border-radius', selected.computed.borderRadius || ''],
    ];
    for (const [prop, val] of defaults) {
      if (!seen.has(prop)) list.push([prop, val]);
    }
    return list;
  })();

  return (
    <section className="devtools-dock" aria-label="Mail Code Inspector">
      <div className="devtools-bar">
        <div className="devtools-bar-group">
          <button
            type="button"
            className={`devtools-tab ${picker ? 'active' : ''}`}
            onClick={togglePicker}
            title="Select an element in the email to inspect it"
          >
            <MousePointerClick size={13} />
            {picker ? 'Picking…' : 'Pick element'}
          </button>
          <span className="devtools-sep" />
          <button type="button" className={`devtools-tab ${tab === 'styles' ? 'active' : ''}`} onClick={() => setTab('styles')}>
            Styles
          </button>
          <button type="button" className={`devtools-tab ${tab === 'computed' ? 'active' : ''}`} onClick={() => setTab('computed')}>
            Computed
          </button>
          <button type="button" className={`devtools-tab ${tab === 'assets' ? 'active' : ''}`} onClick={() => setTab('assets')}>
            Local Assets ({localAssets.length})
          </button>
        </div>
        <div className="devtools-bar-group">
          <button
            type="button"
            className={`secondary small-btn ${copied ? 'copied-flash' : ''}`}
            disabled={!selected}
            onClick={() => void copyOuter()}
          >
            {copied ? <Check size={12} /> : <Copy size={12} />}
            {copied ? 'Copied' : 'Copy outerHTML'}
          </button>
          <button
            type="button"
            className="icon-only small"
            aria-label="Close inspector"
            onClick={() => {
              postToIframe({ type: 'mg-inspector-picker', enabled: false });
              postToIframe({ type: 'mg-inspector-clear' });
              onClose();
            }}
          >
            <X size={14} />
          </button>
        </div>
      </div>

      <div className="devtools-split">
        <div className="devtools-tree-col">
          <div className="devtools-tree" ref={treeRef}>
            {tree ? renderTree(tree) : <div className="devtools-empty">Right-click any element in the email and choose Inspect…</div>}
          </div>
          {selected?.path && selected.path.length > 0 && (
            <div className="devtools-breadcrumb" aria-label="DOM path">
              {selected.path.map((crumb, idx) => (
                <span key={crumb.id} className="dt-crumb-wrap">
                  {idx > 0 && <span className="dt-crumb-sep">›</span>}
                  <button
                    type="button"
                    className={`dt-crumb ${crumb.id === selected.id ? 'active' : ''}`}
                    onClick={() => postToIframe({ type: 'mg-inspector-select', id: crumb.id, scroll: true })}
                  >
                    {crumb.label}
                  </button>
                </span>
              ))}
            </div>
          )}
        </div>

        <div className="devtools-side">
          {tab === 'styles' && selected && (
            <div className="devtools-styles">
              <div className="dt-rule-head">
                element.style {'{'} <small>(live editable)</small>
              </div>
              {editableProps.map(([prop, val]) => (
                <div className="dt-style-row" key={prop}>
                  <span className="dt-attr">{prop}:</span>
                  <input
                    defaultValue={val}
                    key={`${selected.id}:${prop}:${val}`}
                    onBlur={(e) =>
                      postToIframe({ type: 'mg-inspector-style', id: selected.id, prop, value: e.target.value })
                    }
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        postToIframe({
                          type: 'mg-inspector-style',
                          id: selected.id,
                          prop,
                          value: (e.target as HTMLInputElement).value,
                        });
                      }
                    }}
                  />
                  <span>;</span>
                </div>
              ))}
              <div className="dt-add-style-row">
                <input
                  value={newProp}
                  placeholder="property"
                  onChange={(e) => setNewProp(e.target.value)}
                  onKeyDown={(e) => e.key === 'Enter' && addCustomStyle()}
                />
                <span>:</span>
                <input
                  value={newVal}
                  placeholder="value"
                  onChange={(e) => setNewVal(e.target.value)}
                  onKeyDown={(e) => e.key === 'Enter' && addCustomStyle()}
                />
                <button type="button" className="icon-only small" title="Add CSS rule" onClick={addCustomStyle}>
                  <Plus size={12} />
                </button>
              </div>
              <div className="dt-rule-head">{'}'}</div>
              <div className="dt-rule-head" style={{ marginTop: 10 }}>
                computed {'{'}
              </div>
              {['display', 'position', 'fontFamily', 'fontWeight', 'lineHeight', 'width', 'height'].map((k) => (
                <div className="dt-comp-line" key={k}>
                  <span className="dt-attr">{k.replace(/[A-Z]/g, (m) => '-' + m.toLowerCase())}</span>:{' '}
                  <span className="dt-val">{selected.computed[k]}</span>;
                </div>
              ))}
              <div className="dt-rule-head">{'}'}</div>
            </div>
          )}

          {tab === 'computed' && selected && (
            <div className="devtools-computed">
              <div className="dt-box-margin">
                <div className="dt-box-label">margin</div>
                <div className="dt-box-edge-top">{selected.box.mt}</div>
                <div className="dt-box-mid">
                  <span>{selected.box.ml}</span>
                  <div className="dt-box-border">
                    <div className="dt-box-label">border</div>
                    <div className="dt-box-edge-top">{selected.box.bt ?? 0}</div>
                    <div className="dt-box-mid">
                      <span>{selected.box.bl ?? 0}</span>
                      <div className="dt-box-padding">
                        <div className="dt-box-label">padding</div>
                        <div className="dt-box-edge-top">{selected.box.pt}</div>
                        <div className="dt-box-mid">
                          <span>{selected.box.pl}</span>
                          <div className="dt-box-content">
                            {selected.box.width} × {selected.box.height}
                          </div>
                          <span>{selected.box.pr}</span>
                        </div>
                        <div className="dt-box-edge-bot">{selected.box.pb}</div>
                      </div>
                      <span>{selected.box.br ?? 0}</span>
                    </div>
                    <div className="dt-box-edge-bot">{selected.box.bb ?? 0}</div>
                  </div>
                  <span>{selected.box.mr}</span>
                </div>
                <div className="dt-box-edge-bot">{selected.box.mb}</div>
              </div>
            </div>
          )}

          {tab === 'assets' && (
            <div className="devtools-assets">
              <strong>Loaded local &amp; inline assets ({localAssets.length})</strong>
              {localAssets.length === 0 && <p className="field-help">No localhost or CID images in this email.</p>}
              {localAssets.map((a, i) => (
                <div className="dt-asset-card ok" key={i}>
                  <code>{a.url}</code>
                  <small>{a.kind === 'cid' ? 'Inline MIME part' : 'Local machine loopback proxy'}</small>
                </div>
              ))}
              <strong style={{ marginTop: 10, display: 'block' }}>
                Blocked external resources ({blockedAssets.length})
              </strong>
              {blockedAssets.length === 0 && <p className="field-help">0 remote trackers detected.</p>}
              {blockedAssets.map((u, i) => (
                <div className="dt-asset-card blocked" key={i}>
                  <code>{u}</code>
                  <small>Blocked remote host (loopback only)</small>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
