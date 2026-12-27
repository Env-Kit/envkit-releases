/**
 * Something else holds the user's attention: the window is hidden, onboarding isn't done, or a
 * dialog, the tour, the update notice, a toast, the rating card or the star card is on screen.
 * The corner prompts (FeedbackModal, StarPrompt) never open over any of these, nor over each
 * other.
 */
export function uiBusy(): boolean {
  let onboarded = false;
  try {
    onboarded = localStorage.getItem('envkit-onboarded') === '1';
  } catch {
    // no storage: treat as not onboarded yet
  }
  return (
    document.hidden ||
    !onboarded ||
    document.querySelector(
      '[role=dialog], [role=alertdialog], [aria-labelledby="update-notice-title"], [data-toast-stack] > *, [data-feedback-card], [data-star-card]',
    ) !== null
  );
}
