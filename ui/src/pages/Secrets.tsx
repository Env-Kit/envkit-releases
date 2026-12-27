import { SecretsPanel } from './secrets/SecretsPanel';

/** Secrets: API keys, tokens and passwords per project and environment (envkit-core vault.rs). */
export function Secrets() {
  // Full width like Sites and Servers (no centred max-width column).
  return <SecretsPanel />;
}
