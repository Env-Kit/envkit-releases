export type CollectorFramework = 'laravel' | 'symfony';

export interface CollectorStatus {
  framework: CollectorFramework | null;
  installed: boolean;
}
