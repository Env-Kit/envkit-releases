/** A port box holds a whole number from 1 to 65535. */
export function portBoxValid(text: string | undefined): boolean {
  const s = (text ?? '').trim();
  return /^\d{1,5}$/.test(s) && Number(s) >= 1 && Number(s) <= 65535;
}
