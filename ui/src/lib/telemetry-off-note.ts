/**
 * The "needs usage data" note for polls (vote). When the user turned usage
 * data off in Settings → General → About (`general.telemetry = false`), the note points there;
 * otherwise only ENVKIT_NO_TELEMETRY can be the cause and the note keeps saying to remove it.
 */
export function telemetryOffKey(base: 'polls.telemetryOff', general: { telemetry?: boolean } | undefined): string {
  return general?.telemetry === false ? `${base}Settings` : base;
}
