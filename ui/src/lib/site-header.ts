/**
 * Which main action the site page's header offers (#219: "We should able to enable/start disabled
 * website from website show page itself. Right now we have to go to webiste index page and start
 * from there."). A disabled site gets Enable next to Open site, so it can be turned back on without
 * going to the Sites list or the Configuration tab.
 */
export function headerOffersEnable(site: { enabled?: boolean | null } | null | undefined): boolean {
  return site?.enabled === false;
}
