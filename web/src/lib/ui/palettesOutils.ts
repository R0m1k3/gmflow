// Saisie d'un enlèvement de palettes (BMB) : nombre et prix écrits à la main.

/** Nombre de palettes : vide = 0, sinon un entier de 0 à 9 999 ; `null` si mal écrit. */
export function lireNombre(texte: string): number | null {
  const t = texte.replace(/\s/g, '');
  if (t === '') return 0;
  return /^\d{1,4}$/.test(t) ? Number(t) : null;
}

/** Prix HT positif, virgule ou point, quatre décimales au plus ; `null` si mal écrit ou nul. */
export function lirePrix(texte: string): number | null {
  const t = texte.replace(/[\s€]/g, '').replace(',', '.');
  if (!/^\d{1,6}(\.\d{1,4})?$/.test(t)) return null;
  return Number(t) > 0 ? Number(t) : null;
}

/** Prix dans un champ de saisie : « 4,25 », « 4,125 », vide si pas réglé. */
export function ecrirePrix(v: number | null): string {
  if (v === null) return '';
  const [entier, dec = ''] = String(v).split('.');
  return `${entier},${dec.padEnd(2, '0')}`;
}
