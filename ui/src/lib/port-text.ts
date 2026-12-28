/** A port box holds a whole number from `min` (1) to 65535. */
export function portBoxValid(text: string | undefined, min = 1): boolean {
  const s = (text ?? '').trim();
  return /^\d{1,5}$/.test(s) && Number(s) >= min && Number(s) <= 65535;
}
