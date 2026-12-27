import { describe, expect, it } from 'vitest';
import { configReplacesMinio, minioStartLocked } from '../silo';

// After "Switch to SILO" the stopped MinIO
// row still offered Start, and the click threw (engine s3StartConflict, startProcessWithVcHeal):
//   Error occurred in handler for 'envkit:service:start': Error: MinIO is switched to SILO
//   (SILO runs on its ports and data). Use "Switch back to MinIO" on the SILO page first.
// Start is now locked in exactly that state, so the click can't happen.

describe('minioStartLocked (Start on a switched MinIO)', () => {
  it('reads the switch from config, and nothing else counts as switched', () => {
    expect(configReplacesMinio({ services: { silo: { replaces_minio: true } } })).toBe(true);
    expect(configReplacesMinio({ services: { silo: { replaces_minio: false } } })).toBe(false);
    // An existing MinIO user: no services.silo section at all.
    expect(configReplacesMinio({ services: { minio: { enabled: true } } })).toBe(false);
    expect(configReplacesMinio({})).toBe(false);
    expect(configReplacesMinio(null)).toBe(false);
  });

  it('locks only a stopped MinIO while SILO stands in for it', () => {
    expect(minioStartLocked('minio', true)).toBe(true);
    // SILO itself and every other service keep their Start.
    expect(minioStartLocked('silo', true)).toBe(false);
    expect(minioStartLocked('redis', true)).toBe(false);
    // A MinIO that is somehow running keeps its Stop.
    expect(minioStartLocked('minio', true, true)).toBe(false);
  });

  it('never locks MinIO for a user who did not switch (SILO rule)', () => {
    expect(minioStartLocked('minio', false)).toBe(false);
    expect(minioStartLocked('minio', configReplacesMinio({ services: { minio: { enabled: true } } }))).toBe(false);
  });
});
