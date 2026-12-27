// A service that didn't start because a program outside EnvKit holds its port. The reasons are
// supervisor.rs' port check ("port 3306 is in use by pid 4412 (C:\laragon\...\mysqld.exe), which
// is not part of EnvKit. …"). EnvKit's own leftover ("in use by pid 4412" and nothing more) is
// NOT one: its server may still have the data folder open, and a second one on another port
// would run on the same files. Diagnose & repair handles that one.
import type { PortHolder, ServicePorts } from '@shared/ipc';

export interface PortConflict {
  port: number;
  /** What to call the program ("Laragon", "mysqld.exe"); null when it isn't known. */
  holder: string | null;
  /** Windows itself (HTTP.sys, e.g. IIS) holds it: there is no program to close. */
  system: boolean;
}

/** Databases and caches: the services that can move to another port without changing a site's address. */
const MOVABLE = ['mysql', 'postgres', 'redis', 'memcached', 'valkey', 'mongodb'] as const satisfies readonly (keyof ServicePorts)[];
export type MovablePortKey = (typeof MOVABLE)[number];

export function movablePortKey(serviceId: string): MovablePortKey | null {
  return (MOVABLE as readonly string[]).includes(serviceId) ? (serviceId as MovablePortKey) : null;
}

/** The service a port in a message belongs to, when it is a movable one. */
export function serviceOnPort(port: number, ports: Partial<ServicePorts> | null | undefined): MovablePortKey | null {
  return MOVABLE.find((k) => ports?.[k] === port) ?? null;
}

const APPS: [RegExp, string][] = [
  [/[\\/]laragon[\\/]/i, 'Laragon'],
  [/[\\/]xampp[^\\/]*[\\/]/i, 'XAMPP'],
  [/[\\/]wamp(?:64)?[\\/]/i, 'WampServer'],
  [/[\\/](?:Herd|HerdLite)(?:\.app)?[\\/]/i, 'Laravel Herd'],
  [/[\\/]MAMP(?: PRO)?(?:\.app)?[\\/]/i, 'MAMP'],
  [/[\\/]DBngin(?:\.app)?[\\/]/i, 'DBngin'],
  [/[\\/]ServBay[\\/]/i, 'ServBay'],
  [/[\\/](?:com\.docker\.[^\\/]*|Docker(?:\.app)?[\\/].*)$/i, 'Docker'],
  [/[\\/](?:homebrew|Cellar)[\\/]/i, 'Homebrew'],
];

/** The app a program path belongs to, else the program's file name. */
export function holderName(path: string): string {
  const app = APPS.find(([re]) => re.test(path));
  return app ? app[1] : (path.split(/[\\/]/).pop() ?? path);
}

/** The first text that says so wins: pass the shown error, then the engine's raw reason. */
export function portConflict(...texts: (string | null | undefined)[]): PortConflict | null {
  for (const text of texts) {
    if (!text) continue;
    const system = /\bport (\d+) is in use by Windows itself\b/i.exec(text);
    if (system) return { port: Number(system[1]), holder: null, system: true };
    const foreign = /\bport (\d+) is in use by pid ([^\n]*?), which is not part of EnvKit/i.exec(text);
    if (foreign) {
      // "4412 (C:\Program Files (x86)\x\mysqld.exe), 4413 (…)": the first path that names a known app, else the first.
      const names = foreign[2]
        .split(/, (?=\d+(?: \(|$|,))/)
        .map((h) => /^\d+ \((.*)\)$/.exec(h)?.[1])
        .filter((p): p is string => !!p);
      const known = names.find((p) => APPS.some(([re]) => re.test(p)));
      const path = known ?? names[0];
      return { port: Number(foreign[1]), holder: path ? holderName(path) : null, system: false };
    }
    const unknown = /\bport (\d+) is in use by another program\b/i.exec(text);
    if (unknown) return { port: Number(unknown[1]), holder: null, system: false };
  }
  return null;
}

/** The kept start errors without those about a taken port, for the services `over` says are past it. */
export function withoutPortErrors(errors: ReadonlyMap<string, string>, over: (id: string) => boolean): ReadonlyMap<string, string> {
  const left = [...errors].filter(([id, text]) => !(over(id) && portConflict(text)));
  return left.length === errors.size ? errors : new Map(left);
}

/** engine.rs set_web_server: the picked server didn't start and the one before serves again. */
export function switchRolledBack(raw: string): { server: string; previous: string } | null {
  const m = /(\S+) didn't start, so the web server stays ([^:\n]+): /.exec(raw);
  return m && { server: m[1], previous: m[2] };
}

/** engine.rs switch_web_server's refusals, so the window can say them in its own language. */
export type SwitchFailure =
  | { kind: 'didntStart'; server: string; previous: string; reason: string }
  | { kind: 'refused'; server: string; previous: string; reason: string; vhost?: { site: string; file: string } }
  | { kind: 'clash'; server: string; reason: string }
  | { kind: 'stranded'; server: string; previous: string; reason: string; back: string };

export function switchFailure(raw: string): SwitchFailure | null {
  const stayed = switchRolledBack(raw);
  if (stayed) return { kind: 'didntStart', ...stayed, reason: raw.slice(raw.indexOf(`stays ${stayed.previous}: `) + stayed.previous.length + 8).trim() };
  const refused = /(\S+) refused its config, so the web server stays ([^:\n]+): ([\s\S]*?)(?: — the Custom config vhost of site "([^"\n]*)" \(([^\n]*)\) is the cause\.[^\n]*)?$/.exec(raw);
  if (refused) {
    const [, server, previous, reason, site, file] = refused;
    return { kind: 'refused', server, previous, reason: reason.trim(), vhost: site ? { site, file } : undefined };
  }
  const clash = /(\S+) can't become the web server yet: ([\s\S]*)/.exec(raw);
  if (clash) return { kind: 'clash', server: clash[1], reason: clash[2].trim() };
  const stranded = /(\S+) didn't start: ([\s\S]*?) — and going back to (\S+) failed too, so no web server may be running: ([\s\S]*)/.exec(raw);
  return stranded && { kind: 'stranded', server: stranded[1], reason: stranded[2].trim(), previous: stranded[3], back: stranded[4].trim() };
}

/** The sentence for a held port: "Laragon is using port 80.", or the one for an unseen program. */
export function heldSentence(c: PortConflict, t: (key: string, opts: { port: number; app?: string }) => string): string {
  if (c.holder) return t('serviceDetail.portHeld.held', { app: c.holder, port: c.port });
  return t(c.system ? 'serviceDetail.portHeld.system' : 'serviceDetail.portHeld.unknown', { port: c.port });
}

export interface OtherPort {
  /** The port that replaces the held one. */
  port: number;
  /** Web servers: where sites open after the move. */
  https: number | null;
  patch: Partial<ServicePorts>;
}

export interface HeldBy {
  /** "Laragon", "node.exe"; null when the program can't be seen. */
  app: string | null;
  exe: string | null;
  /** The process the Close button is for. */
  pid?: number;
  closable: boolean;
  keep: PortHolder['keep'];
  other: OtherPort | null;
}

/** The name to show and what Close needs, from the engine's answer. */
export function heldBy(report: PortHolder | null, other: OtherPort | null): HeldBy {
  const exe = report?.holders[0]?.exe ?? null;
  return { app: exe ? holderName(exe) : null, exe, pid: report?.holders[0]?.pid, closable: !!report?.closable && !!exe, keep: report?.keep, other };
}
