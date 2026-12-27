// The program outside EnvKit on a port a service needs, and the two ways on: close it, or move to
// a free port. Read once per failure (and again when a button didn't work: `rereadPortHolders`), never polled.
import { useEffect, useState } from 'react';
import { envkit } from '@/lib/envkit';
import { heldBy, movablePortKey, type HeldBy, type OtherPort } from '@/lib/port-conflict';
import { coerceWebServer, isWebServerId } from '../../../shared/web-server';

async function otherPort(serviceId: string, port: number): Promise<OtherPort | null> {
  if (isWebServerId(serviceId)) {
    const s = await envkit.ports.suggestWeb?.(coerceWebServer(serviceId));
    // Only for this server's own ports: a database's port is not freed by moving the web server.
    if (!s?.patch || (s.current && !s.current.includes(port))) return null;
    const moved = Object.values(s.patch).filter((p): p is number => typeof p === 'number');
    // The port in the message is free by now and only the other one is held: still the way on.
    return moved.length ? { port: moved[0], https: s.https, patch: s.patch } : null;
  }
  const key = movablePortKey(serviceId);
  if (!key) return null;
  const s = await envkit.ports.suggest?.(key);
  // An old message about a port the service no longer uses gets no offer.
  return s && s.port !== null && s.current === port ? { port: s.port, https: null, patch: { [key]: s.port } } : null;
}

const readers = new Set<() => void>();

/** A try failed: what is shown may be wrong by now (another program took the port). */
export function rereadPortHolders(): void {
  readers.forEach((read) => read());
}

export function usePortHolder(port: number | null, serviceId: string): HeldBy | null {
  const [held, setHeld] = useState<HeldBy | null>(null);
  useEffect(() => {
    setHeld(null);
    if (port === null) return;
    let live = true;
    let latest = 0;
    const read = () => {
      const mine = ++latest;
      void Promise.all([
        Promise.resolve(envkit.ports.holder?.(port)).catch(() => null),
        otherPort(serviceId, port).catch(() => null),
      ]).then(([report, other]) => live && mine === latest && setHeld(heldBy(report ?? null, other)));
    };
    read();
    readers.add(read);
    return () => {
      live = false;
      readers.delete(read);
    };
  }, [port, serviceId]);
  return held;
}
