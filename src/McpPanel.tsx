import { useEffect, useState } from 'react';
import { Check, Copy, RefreshCw, ShieldCheck, X } from 'lucide-react';
import { errorMessage } from './errors';
import { ThemedSelect } from './ThemedSelect';

export type McpConfigState = {
  httpEnabled: boolean;
  httpRunning: boolean;
  port: number;
  permission: 'read_only' | 'manage_mail' | 'full';
  token: string;
  stdioCommand?: string;
  dataDir?: string;
};

export function McpPanel({ onClose }: { onClose: () => void }) {
  const [cfg, setCfg] = useState<McpConfigState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [copiedKey, setCopiedKey] = useState('');

  useEffect(() => {
    void window.mailgrid
      .request<McpConfigState>('mcp.get')
      .then(setCfg)
      .catch((cause) => setError(errorMessage(cause)));
  }, []);

  const save = async (patch: Record<string, unknown>) => {
    setBusy(true);
    setError('');
    try {
      const next = await window.mailgrid.request<McpConfigState>('mcp.update', patch);
      setCfg((prev) => ({ ...(prev || next), ...next }));
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const copyWithFeedback = async (key: string, value: string, label: string) => {
    try {
      await window.mailgrid.copy(value, label);
      setCopiedKey(key);
      setTimeout(() => setCopiedKey((cur) => (cur === key ? '' : cur)), 1600);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const stdioSnippet = JSON.stringify(
    {
      mcpServers: {
        mailgrid: {
          command: cfg?.stdioCommand || 'mailgrid-mcp',
          args: cfg?.dataDir ? ['--data-dir', cfg.dataDir] : [],
        },
      },
    },
    null,
    2,
  );

  const httpSnippet = JSON.stringify(
    {
      mcpServers: {
        mailgrid: {
          url: `http://127.0.0.1:${cfg?.port || 1080}/mcp`,
          headers: { Authorization: `Bearer ${cfg?.token || ''}` },
        },
      },
    },
    null,
    2,
  );

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <section className="modal wide-modal" role="dialog" aria-modal="true" aria-labelledby="mcp-title">
        <div className="modal-heading">
          <div>
            <span className="eyebrow">MODEL CONTEXT PROTOCOL</span>
            <h2 id="mcp-title">AI Agents (MCP)</h2>
          </div>
          <button className="icon-only" aria-label="Close MCP settings" onClick={onClose}>
            <X size={20} />
          </button>
        </div>

        <p className="modal-intro">
          Connect local AI coding agents to inspect captured emails, wait for verification messages, extract OTPs and links, or send local test mail. Everything stays strictly on 127.0.0.1.
        </p>

        {error && (
          <p className="inline-error" role="alert">
            {error}
          </p>
        )}

        {cfg && (
          <div className="space-y-4">
            <div className="preference-section">
              <h3>Permission tier</h3>
              <div className="field-block">
                <span className="field-label">Allowed agent capabilities</span>
                <ThemedSelect
                  ariaLabel="Allowed agent capabilities"
                  value={cfg.permission}
                  disabled={busy}
                  onChange={(permission) => void save({ permission })}
                  options={[
                    {
                      value: 'read_only',
                      label: 'Read-only',
                      desc: 'Inspect mail, search, wait_for_message, extract OTPs',
                      badge: 'SAFE',
                    },
                    {
                      value: 'manage_mail',
                      label: 'Manage mail',
                      desc: 'Read + mark read, trash/delete, send local emails',
                      badge: 'DEV',
                    },
                    {
                      value: 'full',
                      label: 'Full control',
                      desc: 'Manage mail + create and delete local test accounts',
                      badge: 'ALL',
                    },
                  ]}
                />
              </div>
            </div>

            <div className="preference-section">
              <h3>Loopback HTTP transport</h3>
              <label className="checkbox-label">
                <input
                  type="checkbox"
                  checked={cfg.httpEnabled}
                  disabled={busy}
                  onChange={(e) => void save({ httpEnabled: e.target.checked })}
                />
                Enable local HTTP MCP endpoint (127.0.0.1:{cfg.port}/mcp)
              </label>
              <div className="mcp-row">
                <label>
                  MCP HTTP port
                  <input
                    type="number"
                    min={1024}
                    max={65535}
                    value={cfg.port}
                    disabled={busy}
                    onChange={(e) => setCfg({ ...cfg, port: Number(e.target.value) })}
                    onBlur={() => void save({ port: cfg.port })}
                  />
                </label>
                <div className="mcp-token-actions">
                  <button
                    className={`secondary ${copiedKey === 'token' ? 'copied-flash' : ''}`}
                    onClick={() => void copyWithFeedback('token', cfg.token, 'MCP bearer token')}
                  >
                    {copiedKey === 'token' ? <Check size={14} /> : <Copy size={14} />}
                    {copiedKey === 'token' ? 'Copied' : 'Copy token'}
                  </button>
                  <button
                    className="secondary"
                    disabled={busy}
                    onClick={() => void save({ rotateToken: true })}
                  >
                    <RefreshCw size={14} />
                    Rotate
                  </button>
                </div>
              </div>
              <p className="field-help">
                <ShieldCheck size={13} /> Protected by loopback-only binding, Host/Origin DNS-rebinding checks, and Bearer token authentication. Passwords are never exposed via MCP.
              </p>
            </div>

            <div className="config-heading">
              <div>
                <h3>Stdio client config</h3>
                <p>Recommended for Claude Code, Cursor, Antigravity, and CLI agents.</p>
              </div>
              <button
                className={`primary ${copiedKey === 'stdio' ? 'copied-flash' : ''}`}
                onClick={() => void copyWithFeedback('stdio', stdioSnippet, 'MCP stdio configuration')}
              >
                {copiedKey === 'stdio' ? <Check size={15} /> : <Copy size={15} />}
                {copiedKey === 'stdio' ? 'Copied' : 'Copy stdio JSON'}
              </button>
            </div>
            <pre className="env-config">{stdioSnippet}</pre>

            {cfg.httpEnabled && (
              <>
                <div className="config-heading">
                  <div>
                    <h3>Streamable HTTP config</h3>
                    <p>Status: {cfg.httpRunning ? 'Listening on 127.0.0.1:' + cfg.port : 'Starting…'}</p>
                  </div>
                  <button
                    className={`secondary ${copiedKey === 'http' ? 'copied-flash' : ''}`}
                    onClick={() => void copyWithFeedback('http', httpSnippet, 'MCP HTTP configuration')}
                  >
                    {copiedKey === 'http' ? <Check size={15} /> : <Copy size={15} />}
                    {copiedKey === 'http' ? 'Copied' : 'Copy HTTP JSON'}
                  </button>
                </div>
                <pre className="env-config">{httpSnippet}</pre>
              </>
            )}
          </div>
        )}

        <div className="modal-actions">
          <button className="primary" onClick={onClose}>
            Done
          </button>
        </div>
      </section>
    </div>
  );
}
