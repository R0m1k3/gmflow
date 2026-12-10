// Saisie d'un CA mensuel (RTMP) : « 398 781,00 » ou « 398781.5 » → nombre, sans flottant approximé
// côté serveur (le serveur arrondit au centime et refait le calcul).

/** Montant saisi : espaces (dont insécables) ignorés, virgule ou point, deux décimales au plus. */
export function lireCa(texte: string): number | null {
  const t = texte.replace(/[\s  ]/g, '').replace(',', '.');
  if (!/^\d+(\.\d{1,2})?$/.test(t)) return null;
  return Number(t);
}

/** Valeur d'Apiflow → texte de saisie : « 398781,5 » (virgule, sans zéros inutiles). */
export function texteCa(v: number): string {
  return String(Math.round(v * 100) / 100).replace('.', ',');
}

/** Mois `AAAA-MM` décalé de `n` mois. */
export function decaler(mois: string, n: number): string {
  const [a, m] = mois.split('-').map(Number);
  const d = new Date(Date.UTC(a, m - 1 + n, 1));
  return `${d.getUTCFullYear()}-${String(d.getUTCMonth() + 1).padStart(2, '0')}`;
}
