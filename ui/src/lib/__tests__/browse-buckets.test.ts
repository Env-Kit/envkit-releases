// "Browse buckets" is a new button on existing MinIO / SILO cards: it carries a NewDot until used.
import { describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/envkit', () => ({ envkit: { files: { storage: { local: () => {} } } } }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {} }) }));
vi.mock('react-router-dom', () => ({ useNavigate: () => () => {} }));

const { BROWSE_BUCKETS_FEATURE_ID, browseBucketsItem } = await import('../browse-buckets');

describe('Browse buckets action', () => {
  it('shows the dot until clicked, and a click marks it seen before opening Files', () => {
    expect(BROWSE_BUCKETS_FEATURE_ID).toBe('feat-services-browse-buckets');
    const calls: string[] = [];
    const item = browseBucketsItem({ label: 'Browse buckets', dot: 'DOT', markSeen: () => calls.push('seen'), browse: () => calls.push('browse') });
    expect(item).toMatchObject({ id: 'buckets', label: 'Browse buckets', icon: 'box', adornment: 'DOT' });
    item.onSelect!();
    expect(calls).toEqual(['seen', 'browse']);
    expect(browseBucketsItem({ label: 'x', dot: null, markSeen: () => {}, browse: () => {} }).adornment).toBeUndefined();
  });
});
