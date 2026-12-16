// Ligne d'état et écarts du contrôle de la trame (DocControleTrame.svelte) : `npm test`.
import type { ControleTrame, EcartTrame } from '#lib/types.ts';
import type { Ton } from '#lib/libelles.ts';

const eur = (n: number) => `${n.toLocaleString('fr-FR', { minimumFractionDigits: 2, maximumFractionDigits: 2 })} €`;

/** Tous les écarts de la trame : graves d'abord, arithmétique avant Claude à gravité égale. */
export function ecartsDe(c: ControleTrame): EcartTrame[] {
  // Le total en écart est déjà dit par l'arithmétique : pas deux fois.
  const claude = c.arithmetique.total_ecart ? c.claude.ecarts.filter((e) => e.colonne !== 'total') : c.claude.ecarts;
  const tous = [...c.arithmetique.ecarts, ...claude];
  return [...tous.filter((e) => e.gravite === 'grave'), ...tous.filter((e) => e.gravite !== 'grave')];
}

/** La ligne d'état du contrôle : ton et phrase (pas de ligne quand rien n'est à dire). */
export function ligneControle(c: ControleTrame): { ton: Ton; texte: string } | null {
  const a = c.arithmetique;
  const k = c.claude;
  const ecarts = ecartsDe(c);
  const graves = ecarts.filter((e) => e.gravite === 'grave').length;
  if (a.total_ecart && a.total_trame !== null && a.total_pieces !== null) {
    const t = `Total de la trame ${eur(a.total_trame)} ≠ HT de la pièce ${eur(a.total_pieces)}`;
    return { ton: graves ? 'erreur' : 'alerte', texte: t };
  }
  if (k.etat === 'en_attente' || k.etat === 'en_cours') return { ton: 'info', texte: 'Vérification par Claude en cours…' };
  if (k.etat === 'echec') return { ton: 'alerte', texte: `Vérification par Claude impossible${k.message ? ` : ${k.message}` : ''}` };
  if (k.etat === 'fait' && k.resultat) {
    const n = k.resultat.lignes_conformes;
    const aVoir = ecarts.length;
    if (graves) return { ton: 'erreur', texte: `${graves} écart${graves > 1 ? 's' : ''} grave${graves > 1 ? 's' : ''} avec la pièce` };
    if (aVoir) return { ton: 'alerte', texte: `${aVoir} ligne${aVoir > 1 ? 's' : ''} à regarder` };
    return { ton: 'ok', texte: `Vérifiée par Claude : ${n} ligne${n > 1 ? 's' : ''} conforme${n > 1 ? 's' : ''}` };
  }
  if (graves) return { ton: 'erreur', texte: `${graves} écart${graves > 1 ? 's' : ''} grave${graves > 1 ? 's' : ''} avec la pièce` };
  if (ecarts.length) return { ton: 'alerte', texte: `${ecarts.length} ligne${ecarts.length > 1 ? 's' : ''} à regarder` };
  return null;
}
