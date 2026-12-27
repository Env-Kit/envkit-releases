// 1.0.12-test.6: the MinIO / SILO preset filled port 9000 (PHP's), and Browse buckets on a stopped
// MinIO showed a raw "os error 10061" with no way to start it.
import { describe, expect, it } from 'vitest';
import { localS3Port, localServiceOf, refusedConnection } from '../s3-presets';

const info = (o: Partial<{ installed: boolean; replacesMinio: boolean; minioInstalled: boolean }>) => ({ installed: false, replacesMinio: false, minioInstalled: true, ...o });

describe('local MinIO / SILO', () => {
  it("fills EnvKit's own port, never a constant", () => {
    expect(localS3Port(info({}), { port: 9500 }, null)).toEqual({ service: 'minio', port: 9500 });
    expect(localS3Port(info({ installed: true }), { port: 9500 }, { port: 9510 })).toEqual({ service: 'minio', port: 9500 });
    expect(localS3Port(info({ installed: true, minioInstalled: false }), { port: 9500 }, { port: 9510 })).toEqual({ service: 'silo', port: 9510 });
    expect(localS3Port(info({ installed: true, replacesMinio: true }), { port: 9500 }, { port: 9500 })).toEqual({ service: 'silo', port: 9500 });
    expect(localS3Port(null, null, null)).toBeNull();
  });

  it('knows the connections Browse buckets made', () => {
    expect(localServiceOf('local-minio')).toBe('minio');
    expect(localServiceOf('local-silo')).toBe('silo');
    expect(localServiceOf('minio')).toBeNull();
    expect(localServiceOf(undefined)).toBeNull();
  });

  it('tells a refused connection from other failures', () => {
    expect(refusedConnection("Couldn't reach 127.0.0.1:9500: Connection Failed: No connection could be made because the target machine actively refused it. (os error 10061)")).toBe(true);
    expect(refusedConnection('Connection refused (os error 111)')).toBe(true);
    expect(refusedConnection('Access Denied.')).toBe(false);
    expect(refusedConnection(undefined)).toBe(false);
  });
});
