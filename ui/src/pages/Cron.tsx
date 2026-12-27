import { CronJobs } from '@/components/cron/CronJobs';

/** Every scheduled task; a site's own tasks also show on its page. */
export function Cron() {
  return (
    <div className="flex flex-col gap-5">
      <CronJobs />
    </div>
  );
}
