import type { QuickField } from './constants';

/**
 * The save patch for a QuickSettingsForm. An empty text field means "leave as is" —
 * except fields marked `allowEmpty`, where empty is a real value: clearing phpMyAdmin's
 * config-auth password must save '' (a passwordless root), not keep the old password.
 */
export function buildQuickSettingsPatch(
  fields: readonly QuickField[],
  values: Record<string, string | boolean> | null | undefined,
): Record<string, string | number | boolean> {
  const patch: Record<string, string | number | boolean> = {};
  for (const f of fields) {
    const v = values?.[f.key];
    if (f.type === 'checkbox') {
      patch[f.key] = Boolean(v);
      continue;
    }
    const str = String(v ?? '');
    if (str === '' && !f.allowEmpty) continue;
    patch[f.key] = f.type === 'number' ? Number(str) : str;
  }
  return patch;
}
