import { describe, expect, it } from 'vitest';
import {
  isLogLikeFileName,
  LogPathError,
  logPathProblem,
  MAX_LOG_PATHS,
  normalizeLogPath,
  normalizeLogPaths,
  segmentRegex,
  validLogPaths,
} from '../log-paths';

describe('custom log path validation (#143)', () => {
  it('accepts relative files and globs inside the project', () => {
    for (const p of ['var/log/*.log', 'logs/app-*.log', 'storage/logs/imports/*.log', 'debug.log', 'logs/**/*.log', 'tmp/out-?.txt', 'logs/app.log.1', 'logs/app.log.*', 'run/worker.err', 'var/log/app.ndjson']) {
      expect(logPathProblem(p), p).toBeNull();
    }
  });

  it('normalizes backslashes, whitespace and a leading ./', () => {
    expect(normalizeLogPath(' .\\var\\log\\*.log ')).toBe('var/log/*.log');
    expect(normalizeLogPaths(['./logs/a.log'])).toEqual(['logs/a.log']);
  });

  it('keeps every pattern inside the site root', () => {
    expect(logPathProblem('/var/log/app.log')).toBe('absolute');
    expect(logPathProblem('C:/logs/app.log')).toBe('absolute');
    expect(logPathProblem('c:\\logs\\app.log')).toBe('absolute');
    expect(logPathProblem('\\\\server\\share\\app.log')).toBe('absolute');
    expect(logPathProblem('~/logs/app.log')).toBe('absolute');
    expect(logPathProblem('../shared/logs/api.log')).toBe('parent');
    expect(logPathProblem('logs/../../etc/app.log')).toBe('parent');
    expect(logPathProblem('logs/./app.log')).toBe('parent');
    expect(logPathProblem('logs//app.log')).toBe('parent');
  });

  it('only matches log-like file names, never .env or source files', () => {
    expect(logPathProblem('.env')).toBe('extension');
    expect(logPathProblem('config/*.php')).toBe('extension');
    expect(logPathProblem('composer.json')).toBe('extension');
    expect(logPathProblem('logs/*')).toBe('extension');
    expect(logPathProblem('logs/app.log.gz')).toBe('extension');
    expect(isLogLikeFileName('app.log.3')).toBe(true);
    expect(isLogLikeFileName('app.log.gz')).toBe(false);
    expect(isLogLikeFileName('.env')).toBe(false);
  });

  it('rejects bad characters, misplaced ** and empty rows', () => {
    expect(logPathProblem('')).toBe('required');
    expect(logPathProblem('   ')).toBe('required');
    expect(logPathProblem('logs/"a".log')).toBe('chars');
    expect(logPathProblem('logs/a|b.log')).toBe('chars');
    expect(logPathProblem('logs/a\u0000.log')).toBe('chars');
    expect(logPathProblem('logs/a**b/x.log')).toBe('globSegment');
    expect(logPathProblem('logs/**')).toBe('globSegment');
    expect(logPathProblem(`${'a/'.repeat(120)}x.log`)).toBe('tooLong');
  });

  it('normalizeLogPaths names the first bad row and refuses duplicates and too many rows', () => {
    expect(() => normalizeLogPaths(['logs/a.log', '../x.log'])).toThrow(LogPathError);
    try {
      normalizeLogPaths(['logs/a.log', '../x.log']);
    } catch (err) {
      expect((err as LogPathError).index).toBe(1);
      expect((err as LogPathError).problem).toBe('parent');
    }
    expect(() => normalizeLogPaths(['a.log', './a.log'])).toThrow(/only be listed once/);
    expect(() => normalizeLogPaths(Array.from({ length: MAX_LOG_PATHS + 1 }, (_, i) => `l${i}.log`))).toThrow(/at most/);
    expect(normalizeLogPaths(null)).toEqual([]);
  });

  it('validLogPaths drops bad rows instead of throwing (hand-edited data)', () => {
    expect(validLogPaths(['logs/a.log', '/etc/passwd', 42, 'logs/a.log', '.env', 'b.txt'])).toEqual(['logs/a.log', 'b.txt']);
    expect(validLogPaths('logs/a.log')).toEqual([]);
  });

  it('segmentRegex matches one segment with * and ?, escaping the rest', () => {
    const re = segmentRegex('app-*.log', false);
    expect(re.test('app-2026-10-20.log')).toBe(true);
    expect(re.test('app-.log')).toBe(true);
    expect(re.test('xapp-1.log')).toBe(false);
    expect(re.test('app-1.logx')).toBe(false);
    expect(segmentRegex('a?.log', false).test('ab.log')).toBe(true);
    expect(segmentRegex('a?.log', false).test('abc.log')).toBe(false);
    expect(segmentRegex('a+(b).log', false).test('a+(b).log')).toBe(true);
    expect(segmentRegex('APP.log', true).test('app.LOG')).toBe(true);
  });
});
