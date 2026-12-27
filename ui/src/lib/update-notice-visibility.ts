/**
 * Is the update notice put off for this version ("Later")? Both an available and a
 * downloaded update can be put off; the titlebar chip reopens it and a newer
 * version shows again. A required update and a running download are never hidden
 * here (the download has its own "Continue in background").
 *
 * #151: this used to be `state === 'available'` only, so Later on "Update ready"
 * recorded the dismissal and left the modal on screen.
 */
export function updateNoticeHidden(o: {
  required: boolean;
  state: string | undefined;
  version: string | undefined;
  dismissed: string | null;
}): boolean {
  if (o.required || !o.version) return false;
  if (o.state !== 'available' && o.state !== 'downloaded') return false;
  return o.dismissed === o.version;
}

/**
 * Does a required, downloaded update restart the app on its own countdown? Not while
 * it installs, and not for the release whose install just failed: the same failure
 * would come back every minute (its Restart button still tries).
 */
export function requiredCountdownRuns(o: {
  required: boolean;
  state: string | undefined;
  version: string | undefined;
  installing: boolean;
  failedInstall: string | null;
}): boolean {
  if (!o.required || o.state !== 'downloaded' || o.installing) return false;
  return !(o.version !== undefined && o.failedInstall === o.version);
}
