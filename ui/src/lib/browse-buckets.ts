/**
 * "Browse buckets" on the MinIO / SILO cards: opens Files on that service through a storage
 * connection the daemon makes once (files.storage.local) and keeps pointed at the right port.
 */
import { useCallback, type ReactNode } from 'react';
import { useNavigate } from 'react-router-dom';
import type { ActionBarItem } from '@/components/ui/ActionBar';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

/** useSeenFeature id: the new button on the MinIO / SILO cards (the service page's button also marks it seen). */
export const BROWSE_BUCKETS_FEATURE_ID = 'feat-services-browse-buckets';

/** The cards' "Browse buckets" action: its NewDot until the first click, which marks it seen. */
export function browseBucketsItem(o: { label: string; dot: ReactNode | null; markSeen: () => void; browse: () => void }): ActionBarItem {
  return {
    id: 'buckets',
    label: o.label,
    icon: 'box',
    variant: 'ghost',
    ...(o.dot ? { adornment: o.dot } : {}),
    onSelect: () => {
      o.markSeen();
      o.browse();
    },
  };
}

export const BROWSE_BUCKETS_SERVICES = ['minio', 'silo'] as const;
export type BucketService = (typeof BROWSE_BUCKETS_SERVICES)[number];

export function canBrowseBuckets(id: string): id is BucketService {
  return (BROWSE_BUCKETS_SERVICES as readonly string[]).includes(id) && !!envkit.files?.storage?.local;
}

export function useBrowseBuckets(): (service: BucketService) => Promise<void> {
  const navigate = useNavigate();
  const toast = useToast();
  return useCallback(
    async (service: BucketService) => {
      try {
        const c = await envkit.files!.storage.local(service);
        navigate(`/files?storage=${encodeURIComponent(c.conn)}`);
      } catch (e) {
        toast.error(errText(e));
      }
    },
    [navigate, toast],
  );
}
