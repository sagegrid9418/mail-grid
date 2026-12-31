import { useEffect, useState } from 'react';
import { errorMessage } from './errors';
import { LanguagePicker } from './LanguagePicker';
import { ThemedSelect } from './ThemedSelect';
import { setLanguage, t } from './i18n';
import type { SetupChoices } from '../desktop/preferences';

export function FirstLaunch({
  initial,
  onComplete,
  migrationNotice,
}: {
  initial: SetupChoices;
  migrationNotice?: boolean;
  onComplete: () => void;
}) {
  const [value, setValue] = useState(initial);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    void setLanguage(value.language);
  }, [value.language]);

  useEffect(() => {
    const media = matchMedia('(prefers-color-scheme:dark)');
    const apply = () => {
      const dark = value.theme === 'dark' || (value.theme === 'system' && media.matches);
      document.documentElement.dataset.theme = dark ? 'dark' : 'light';
      document.documentElement.dataset.style = document.documentElement.dataset.style || 'modern';
      document.documentElement.dataset.accent = document.documentElement.dataset.accent || 'indigo';
      document.documentElement.style.colorScheme = dark ? 'dark' : 'light';
    };
    apply();
    media.addEventListener('change', apply);
    return () => media.removeEventListener('change', apply);
  }, [value.theme]);

  const update = (patch: Partial<SetupChoices>) => {
    const next = { ...value, ...patch };
    setValue(next);
    void window.mailgrid.request('onboarding.draft', next).catch(() => {});
  };

  const finish = async () => {
    setBusy(true);
    setError('');
    try {
      await window.mailgrid.request('onboarding.complete', value);
      onComplete();
    } catch (cause) {
      setError(cause instanceof Error ? errorMessage(cause) : t('Setup could not be saved. Please try again.'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <main className="first-launch">
      <section className="setup-intro">
        <span className="eyebrow">MAIL GRID</span>
        <h1>{t('Make yourself at home.')}</h1>
        <p>{t('Choose how Mail Grid looks and checks for updates. Every email stays on your computer.')}</p>
        <p className="field-help">{t('You can change these choices later in Settings. You may quit now and finish setup when you return.')}</p>
      </section>

      <section className="setup-preferences" aria-label={t('Set up Mail Grid')}>
        {migrationNotice && value.language === 'en' && (
          <p className="field-help" role="status">
            {t('Your previous language is not available as a complete offline translation. English is selected.')}
          </p>
        )}
        <LanguagePicker value={value.language} onChange={(language) => update({ language })} />
        <div className="field-block">
          <span className="field-label">{t('Theme')}</span>
          <ThemedSelect
            ariaLabel={t('Theme')}
            value={value.theme}
            onChange={(theme) => update({ theme: theme as SetupChoices['theme'] })}
            options={[
              { value: 'system', label: t('Use system'), badge: 'OS' },
              { value: 'dark', label: t('Dark'), badge: 'NIGHT' },
              { value: 'light', label: t('Light'), badge: 'DAY' },
            ]}
          />
        </div>
        <div className="field-block">
          <span className="field-label">{t('Update downloads')}</span>
          <ThemedSelect
            ariaLabel={t('Update downloads')}
            value={value.preference}
            onChange={(preference) => update({ preference: preference as SetupChoices['preference'] })}
            options={[
              { value: 'manual', label: t('Manual'), badge: 'USER' },
              { value: 'automatic', label: t('Automatic'), badge: 'AUTO' },
            ]}
          />
        </div>
        <label className="checkbox-label">
          <input
            type="checkbox"
            checked={value.automaticChecks}
            onChange={(e) => update({ automaticChecks: e.target.checked })}
          />
          {t('Check automatically for updates')}
        </label>
        <p className="field-help">{t('Automatic downloads do not install updates. You choose when Mail Grid updates and restarts.')}</p>
        {error && (
          <p className="inline-error" role="alert">
            {error}
          </p>
        )}
        <button className="primary" disabled={busy} onClick={finish}>
          {t(busy ? 'Saving…' : 'Finish setup')}
        </button>
      </section>
    </main>
  );
}
