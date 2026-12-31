import i18next from 'i18next';
import { describe, expect, it } from 'vitest';
import { resources } from '../locales';
import { installTrayLabels, trayLabels } from '../tray-labels';
import type { TrayLabels } from '@shared/ipc';

// envkit-releases #223: "The tray context menu still appears in English even when the app UI is
// set to Russian." The page now sends the menu's texts to the shell in its language.

async function makeI18n() {
  const i = i18next.createInstance();
  await i.init({ resources, lng: 'en', fallbackLng: 'en', interpolation: { escapeValue: false } });
  return i;
}

const tick = () => new Promise((r) => setTimeout(r, 0));

describe('tray labels', () => {
  it('reads every label in English, count templates with their placeholders', async () => {
    const i = await makeI18n();
    expect(trayLabels(i)).toEqual({
      open: 'Open EnvKit',
      startAll: 'Start all',
      stopAll: 'Stop all',
      settings: 'Settings',
      quit: 'Quit',
      noServices: 'No services installed yet',
      runningOf: '{{running}} of {{total}} running',
      failedCount: '{{n}} failed',
      disconnected: 'EnvKit engine is not connected',
      connecting: 'Connecting…',
      noTray: expect.stringMatching(/^This desktop has no tray/),
      noWindow: expect.stringMatching(/WebView2 didn't start/),
      cancel: 'Cancel',
      backupTitle: 'Automatic backup problem',
      backupBody: expect.stringContaining('{{site}}'),
    });
  });

  it('follows the language, a community language file too, and sends a change once', async () => {
    const i = await makeI18n();
    const sent: TrayLabels[] = [];
    const stop = installTrayLabels(i, (l) => void sent.push(l));
    await tick();
    expect(sent).toHaveLength(1);
    expect(sent[0].quit).toBe('Quit');

    // A community ru.json (<data>/locales) registered after first paint, then picked.
    i.addResourceBundle('ru', 'translation', {
      tray: { openEnvKit: 'Открыть EnvKit', quit: 'Выход', runningOf: 'Запущено {{running}} из {{total}}' },
      topbar: { startAll: 'Запустить все', stopAll: 'Остановить все' },
      nav: { settings: 'Настройки' },
    });
    await i.changeLanguage('ru');
    await tick();
    const last = sent[sent.length - 1];
    expect(last.open).toBe('Открыть EnvKit');
    expect(last.settings).toBe('Настройки');
    expect(last.runningOf).toBe('Запущено {{running}} из {{total}}');
    // Not in the file: English.
    expect(last.noServices).toBe('No services installed yet');

    const count = sent.length;
    await i.changeLanguage('ru');
    await tick();
    expect(sent).toHaveLength(count);
    stop();
  });

  it('a community language picked before the launch reaches the tray when its file loads (#236)', async () => {
    // #236: "When I select Russian as the language, close the app, and launch it again, the
    // tray menu remains in English." At launch the saved language is already ru, and ru.json
    // is registered afterwards, with no languageChanged.
    const i = i18next.createInstance();
    // A copy: i18next merges added bundles into the object it was given, shared across tests.
    await i.init({ resources: { en: structuredClone(resources.en) }, lng: 'ru', fallbackLng: 'en', interpolation: { escapeValue: false } });
    const sent: TrayLabels[] = [];
    const stop = installTrayLabels(i, (l) => void sent.push(l));
    await tick();
    expect(sent[sent.length - 1].quit).toBe('Quit');

    i.addResourceBundle('ru', 'translation', { tray: { quit: 'Выход' }, nav: { settings: 'Настройки' } }, true, true);
    await tick();
    const last = sent[sent.length - 1];
    expect(last.quit).toBe('Выход');
    expect(last.settings).toBe('Настройки');

    stop();
    const count = sent.length;
    i.addResourceBundle('ru', 'translation', { tray: { quit: 'Закрыть' } }, true, true);
    await tick();
    expect(sent).toHaveLength(count);
  });

  it('every built-in language has the tray texts', async () => {
    const { localeLoaders } = await import('../locales');
    for (const [code, load] of Object.entries(localeLoaders)) {
      const mod = await load();
      const tray = (mod.default.translation as { tray: Record<string, string> }).tray;
      expect(tray.engineDisconnected, code).toBeTruthy();
      expect(tray.connecting, code).toBeTruthy();
      expect(tray.runningOf, code).toContain('{{running}}');
      expect(tray.failedCount, code).toContain('{{n}}');
    }
  });
});
