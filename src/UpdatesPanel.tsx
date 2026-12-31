import { t as translate, currentLanguage, number } from './i18n';
import { errorMessage } from './errors';
import { useEffect, useState } from 'react';
import { ArrowDownToLine, RefreshCw, ShieldCheck, X } from 'lucide-react';
import { ThemedSelect } from './ThemedSelect';
import type { UpdateSnapshot } from '../desktop/updates';

export function UpdatesPanel({
  state,
  onClose,
  onChange,
  hasDraft,
}: {
  state: UpdateSnapshot | null;
  onClose: () => void;
  onChange: (state: UpdateSnapshot) => void;
  hasDraft: boolean;
}) {
  const [error, setError] = useState('');
  const [working, setWorking] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  useEffect(() => {
    setConfirmed(false);
  }, [state?.release?.version]);

  const run = async (method: string, params?: unknown) => {
    setWorking(true);
    setError('');
    try {
      onChange(await window.mailgrid.request<UpdateSnapshot>(method, params));
    } catch (cause) {
      setError(translate(cause instanceof Error ? cause.message : 'Update action failed.'));
    } finally {
      setWorking(false);
    }
  };

  const phase = state?.phase;
  const busy =
    working ||
    phase === 'checking' ||
    ['downloading', 'retrying', 'verifying'].includes(phase || '') ||
    phase === 'installing';

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <section className="modal wide-modal updates-modal" role="dialog" aria-modal="true" aria-labelledby="updates-title">
        <div className="modal-heading">
          <div>
            <span className="eyebrow">{translate('MAIL GRID RELEASES')}</span>
            <h2 id="updates-title">{translate('Software updates')}</h2>
          </div>
          <button className="icon-only" aria-label={translate('Close updates')} onClick={onClose}>
            <X size={20} />
          </button>
        </div>

        <p className="modal-intro">
          {translate('Installed version {version}. Your mail and accounts stay on this computer.', {
            version: state?.currentVersion || '…',
          })}
        </p>

        {state?.release ? (
          <div className="update-release">
            <span className="eyebrow">
              {phase === 'ready' ? translate('READY TO INSTALL') : translate('NEW VERSION')}
            </span>
            <h3>
              {state.release.title}{' '}
              <small>
                {translate('v')}
                {state.release.version}
              </small>
            </h3>
            <p className="field-help">
              {new Date(state.release.publishedAt).toLocaleDateString(currentLanguage())}
              {state.size
                ? ` · ${new Intl.NumberFormat(currentLanguage(), { maximumFractionDigits: 1 }).format(state.size / 1048576)} MB`
                : ''}
            </p>
            <pre className="update-notes">{state.release.notes}</pre>
          </div>
        ) : (
          <p>
            {phase === 'idle' && state?.checkedAt
              ? translate('You’re up to date.')
              : phase === 'checking'
                ? translate('Checking for a new release…')
                : translate('Check for the latest improvements and fixes.')}
          </p>
        )}

        {(error || state?.error) && (
          <p className="inline-error" role="alert">
            {errorMessage(error || state?.error || '')}
          </p>
        )}

        {(['downloading', 'retrying', 'paused', 'verifying'].includes(phase || '') ||
          (phase === 'error' && !!state?.savedBytes)) && (
          <div className="update-progress" role="status">
            <div className="mg-progress-track" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(state?.progress || 0)}>
              <div className="mg-progress-fill" style={{ width: `${Math.min(100, Math.max(0, state?.progress || 0))}%` }} />
            </div>
            <span>
              {phase === 'error'
                ? translate('Update download failed.')
                : phase === 'verifying'
                  ? translate('Verifying download…')
                  : phase === 'paused'
                    ? translate('Download paused')
                    : phase === 'retrying'
                      ? translate('Connection interrupted. Retrying at {time}.', {
                          time: state?.retryAt ? new Date(state.retryAt).toLocaleTimeString(currentLanguage()) : '',
                        })
                      : translate('Downloading {percent}%', { percent: number(Math.floor(state?.progress || 0)) })}
            </span>
            <small>
              {translate('{saved} MB of {total} MB saved', {
                saved: number(Math.floor((state?.savedBytes || 0) / 1048576)),
                total: number(Math.ceil((state?.totalBytes || state?.size || 0) / 1048576)),
              })}
            </small>
            {state?.notice && <p>{translate(state.notice)}</p>}
            {phase === 'paused' ? (
              <button className="secondary" onClick={() => void run('updates.resume')}>
                {translate('Resume')}
              </button>
            ) : (
              phase !== 'error' && (
                <button className="secondary" onClick={() => void run('updates.pause')}>
                  {translate('Pause')}
                </button>
              )
            )}
            <button className="secondary" onClick={() => void run('updates.cancel')}>
              {translate('Cancel download')}
            </button>
          </div>
        )}

        <div className="preference-section">
          <h3>{translate('Update preferences')}</h3>
          <div className="field-block">
            <span className="field-label">{translate('Update mode')}</span>
            <ThemedSelect
              ariaLabel={translate('Update mode')}
              value={state?.preference || 'manual'}
              disabled={busy}
              onChange={(preference) =>
                void run('updates.preferences', {
                  preference,
                  automaticChecks: state?.automaticChecks !== false,
                })
              }
              options={[
                { value: 'manual', label: translate('Manual'), badge: 'USER' },
                { value: 'automatic', label: translate('Automatic download'), badge: 'AUTO' },
              ]}
            />
          </div>
          <p className="field-help">
            {state?.effectiveMode === 'automatic'
              ? translate('New versions download in the background. Installation always needs your approval.')
              : translate('We show new versions, and you choose when to download and install.')}{' '}
            {translate('You control this setting on this computer.')}
          </p>
          <label className="checkbox-label">
            <input
              type="checkbox"
              checked={state?.automaticChecks !== false}
              disabled={busy}
              onChange={(t) =>
                void run('updates.preferences', {
                  preference: state?.preference || 'manual',
                  automaticChecks: t.target.checked,
                })
              }
            />
            {translate('Check automatically for updates')}
          </label>
          <p className="field-help">
            {translate('No email content, account passwords, or installation identifier is ever sent.')}
          </p>
        </div>

        {phase === 'ready' && (
          <div className="preference-section">
            <p>
              {translate('Updating briefly disconnects mail clients and restarts Mail Grid. Stored mail and settings are preserved.')}
            </p>
            {hasDraft && (
              <label className="checkbox-label">
                <input type="checkbox" checked={confirmed} onChange={(e) => setConfirmed(e.target.checked)} />
                {translate('Discard my unsent compose text and update')}
              </label>
            )}
          </div>
        )}

        <p className="field-help">
          <ShieldCheck size={14} />
          {translate(' Release signatures and file integrity are verified before installation.')}
        </p>

        <div className="modal-actions">
          <button className="secondary" onClick={onClose}>
            {translate('Later')}
          </button>
          {phase !== 'ready' && !['downloading', 'retrying', 'paused', 'verifying'].includes(phase || '') && (
            <button className="secondary" disabled={busy || phase === 'unsupported'} onClick={() => void run('updates.check')}>
              <RefreshCw size={15} />
              {translate('Check now')}
            </button>
          )}
          {state?.release && ['available', 'error'].includes(phase || '') && (
            <button className="primary" disabled={busy} onClick={() => void run('updates.download')}>
              <ArrowDownToLine size={15} />
              {translate('Download update')}
            </button>
          )}
          {phase === 'ready' && (
            <button className="primary" disabled={busy || (hasDraft && !confirmed)} onClick={() => void run('updates.install')}>
              {translate('Update now')}
            </button>
          )}
        </div>
      </section>
    </div>
  );
}
