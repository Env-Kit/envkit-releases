import type { SiteClonePlan } from '@shared/site-clone';

export interface CloneForm {
  newName: string;
  dbName: string;
  skipUploads: boolean;
}

export interface CloneFormView {
  /** The plan answers the name in the field (not one typed before the last answer). */
  current: boolean;
  isWordPress: boolean;
  /** "Skip uploads" is offered: a WordPress site with something in its uploads folder. */
  showSkipUploads: boolean;
  /** Bytes the copy takes with the current choices. */
  copySize: number;
  canSubmit: boolean;
}

/** What the Duplicate dialog shows and allows for a plan and the fields as they are. */
export function cloneFormView(plan: SiteClonePlan | null, form: CloneForm): CloneFormView {
  const name = form.newName.trim();
  const current = plan !== null && plan.newName === name;
  const isWordPress = plan?.kind === 'wordpress' || plan?.kind === 'bedrock';
  const showSkipUploads = Boolean(isWordPress && plan && plan.uploadsSize > 0);
  const skipping = showSkipUploads && form.skipUploads;
  const copySize = plan ? plan.size - (skipping ? plan.uploadsSize : 0) : 0;
  const canSubmit = Boolean(plan && current && name && plan.blockers.length === 0 && (!plan.database || form.dbName.trim()));
  return { current, isWordPress, showSkipUploads, copySize, canSubmit };
}
