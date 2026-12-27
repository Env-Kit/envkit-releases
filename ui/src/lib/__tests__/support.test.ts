import { describe, expect, it } from 'vitest';
import { DISABLED_SUPPORT, type SupportConfig } from '../../../../shared/support';
import {
  formatSupportAmount,
  shouldShowSupportCard,
  supportProgress,
} from '../support';

const config: SupportConfig = {
  enabled: true,
  url: 'https://github.com/sponsors/Env-Kit',
  goal: 400,
  raised: 140,
  currency: 'USD',
};
const visible = {
  config,
  onboarded: true,
};

describe('shouldShowSupportCard', () => {
  it('shows once enabled and onboarded', () => {
    expect(shouldShowSupportCard(visible)).toBe(true);
  });

  it('hides when the remote config is off', () => {
    expect(shouldShowSupportCard({ ...visible, config: DISABLED_SUPPORT })).toBe(false);
  });

  it('hides until onboarding is finished', () => {
    expect(shouldShowSupportCard({ ...visible, onboarded: false })).toBe(false);
  });

});

describe('supportProgress', () => {
  it('is the raised/goal fraction, clamped', () => {
    expect(supportProgress({ goal: 400, raised: 140 })).toBeCloseTo(0.35);
    expect(supportProgress({ goal: 400, raised: 900 })).toBe(1);
  });

  it('is null without a goal (no bar)', () => {
    expect(supportProgress({ goal: 0, raised: 140 })).toBeNull();
  });
});

describe('formatSupportAmount', () => {
  it('formats whole currency units', () => {
    expect(formatSupportAmount(140, 'USD', 'en')).toBe('$140');
    expect(formatSupportAmount(400, 'USD', 'en')).toBe('$400');
    expect(formatSupportAmount(139.6, 'USD', 'en')).toBe('$140');
  });

  it('keeps Latin digits in Arabic and Persian', () => {
    expect(formatSupportAmount(140, 'USD', 'ar')).toBe('$140');
    expect(formatSupportAmount(140, 'USD', 'fa')).toBe('$140');
  });

  it('formats other currencies', () => {
    expect(formatSupportAmount(50, 'EUR', 'de')).toMatch(/50/);
    expect(formatSupportAmount(50, 'EUR', 'de')).toMatch(/€/);
  });
});
