import { extensions } from '@extensions';
import type { ReadyServer, ServerSource } from '@/extensions/slots';

/** A ready server with the source it came from (a row on top of the session list). */
export interface ReadySession extends ReadyServer {
  source: ServerSource;
}

/** The source a tab or a quick connection belongs to, and the server's id there; null for every other one. */
export function sourceOf(of: object | null | undefined): { source: ServerSource; id: string } | null {
  for (const source of extensions.serverSources) {
    const id = (of as Record<string, unknown> | null | undefined)?.[source.field];
    if (typeof id === 'string' && id) return { source, id };
  }
  return null;
}

/** The field that ties a tab or a connection to its source, to copy onto another one (else nothing). */
export function sourceFields(of: object | null | undefined): Record<string, string> {
  const s = sourceOf(of);
  return s ? { [s.source.field]: s.id } : {};
}

/** Every source's servers. One that can't be asked has none. */
export async function loadReadySessions(): Promise<ReadySession[]> {
  const lists = await Promise.all(
    extensions.serverSources.map((source) =>
      source.load().then(
        (servers) => servers.map((s) => ({ ...s, source })),
        () => [],
      ),
    ),
  );
  return lists.flat();
}

/** What connecting to a ready server asks for: EnvKit's key, as root. */
export function readyRequest(s: Pick<ReadySession, 'id' | 'name' | 'host' | 'source'>) {
  const to = { name: s.name, host: s.host, port: 22, user: 'root', auth: 'envkit' as const, [s.source.field]: s.id };
  return { quick: { ...to }, label: { ...to } };
}
