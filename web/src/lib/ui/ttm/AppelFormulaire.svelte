<script lang="ts">
  // Saisie à la main d'un appel TTM (rattrapage depuis janvier) ou correction d'un appel lu.
  // Un appel déjà facturé dans GMFlow ne se modifie plus (le serveur le refuse).
  import { message } from '#lib/api.ts';
  import { nomCourtSociete } from '#lib/libelles.ts';
  import { societe } from '#lib/societe.svelte.ts';
  import type { EntreeAppel, FicheAppelTtm } from '#lib/types.ts';
  import Bandeau from '../Bandeau.svelte';
  import Champ from '../Champ.svelte';
  import { appelsTtm } from './ttm.ts';

  let {
    fiche = null,
    onenregistre,
    onannule
  }: {
    fiche?: FicheAppelTtm | null;
    onenregistre: (f: FicheAppelTtm) => void;
    onannule: () => void;
  } = $props();

  type LigneSaisie = { date: string; matiere: string; quantite: string; prix: string; montant: string };
  const vide = (): LigneSaisie => ({ date: '', matiere: '', quantite: '', prix: '', montant: '' });
  const texte = (v: number | null | undefined) => (v === null || v === undefined ? '' : String(v));

  // Valeurs de départ : la fiche corrigée, sinon une feuille vierge (la société choisie en haut).
  // svelte-ignore state_referenced_locally
  let numero = $state(fiche?.numero ?? '');
  // svelte-ignore state_referenced_locally
  let societeId = $state(String(fiche?.societe_id ?? societe.id ?? ''));
  // svelte-ignore state_referenced_locally
  let dateAppel = $state(fiche?.date_appel ?? '');
  // svelte-ignore state_referenced_locally
  let compte = $state(fiche?.compte ?? '');
  // svelte-ignore state_referenced_locally
  let conditions = $state(fiche?.conditions ?? '');
  // svelte-ignore state_referenced_locally
  let totalHt = $state(texte(fiche?.total_ht));
  // svelte-ignore state_referenced_locally
  let note = $state(fiche?.note ?? '');
  // svelte-ignore state_referenced_locally
  let lignes = $state<LigneSaisie[]>(
    fiche?.lignes.length
      ? fiche.lignes.map((l) => ({
          date: l.date_ligne ?? '',
          matiere: l.matiere,
          quantite: texte(l.quantite),
          prix: texte(l.prix_tonne),
          montant: texte(l.montant_ht)
        }))
      : [vide()]
  );
  let enCours = $state(false);
  let erreur = $state('');

  const nombre = (s: string): number | null => {
    const t = s.trim().replace(',', '.');
    if (t === '') return null;
    const n = Number(t);
    return Number.isFinite(n) ? n : NaN;
  };

  async function enregistrer(e: Event) {
    e.preventDefault();
    erreur = '';
    const valeurs = [totalHt, ...lignes.flatMap((l) => [l.quantite, l.prix, l.montant])].map(nombre);
    if (valeurs.some((v) => Number.isNaN(v))) {
      erreur = 'Un nombre est mal écrit : tonnes, prix et montants sont des chiffres (virgule ou point).';
      return;
    }
    const corps: EntreeAppel = {
      numero: numero.trim(),
      societe_id: societeId ? Number(societeId) : null,
      date_appel: dateAppel || null,
      compte: compte.trim() || null,
      periode_debut: null,
      periode_fin: null,
      conditions: conditions.trim() || null,
      total_ht: nombre(totalHt),
      note: note.trim() || null,
      lignes: lignes
        .filter((l) => l.matiere.trim() || l.quantite.trim() || l.montant.trim())
        .map((l) => ({
          date_ligne: l.date || null,
          matiere: l.matiere.trim(),
          quantite: nombre(l.quantite),
          unite: 'T',
          prix_tonne: nombre(l.prix),
          montant_ht: nombre(l.montant)
        }))
    };
    enCours = true;
    try {
      onenregistre(fiche ? await appelsTtm.modifier(fiche.id, corps) : await appelsTtm.creer(corps));
    } catch (x) {
      erreur = message(x);
    } finally {
      enCours = false;
    }
  }
</script>

<form class="form-appel" onsubmit={enregistrer}>
  <h2>{fiche ? `Corriger l'appel ${fiche.numero}` : 'Ajouter un appel à la main'}</h2>
  <p class="muted">
    Pour rattraper un appel reçu depuis janvier. Les tonnes, le prix à la tonne et le montant sont recopiés tels qu'ils sont
    imprimés sur l'appel : le montant vide se calcule (tonnes × prix).
  </p>
  <div class="grille">
    <Champ libelle="N° de pièce" bind:valeur={numero} requis placeholder="07-26110119" />
    <Champ
      libelle="Société"
      bind:valeur={societeId}
      options={[
        { valeur: '', libelle: 'À choisir' },
        ...societe.liste.map((s) => ({ valeur: String(s.id), libelle: nomCourtSociete(s.raison_sociale) }))
      ]}
    />
    <Champ libelle="Date de l'appel" type="date" bind:valeur={dateAppel} />
    <Champ libelle="Compte fournisseur" bind:valeur={compte} placeholder="401FRODIS" />
    <Champ libelle="Total HT imprimé" bind:valeur={totalHt} inputmode="decimal" aide="Vide : somme des lignes." />
    <Champ libelle="Conditions" bind:valeur={conditions} placeholder="Virement à 45 jours fin de mois" />
  </div>

  <h3>Lignes</h3>
  <div class="lignes">
    <div class="entete" aria-hidden="true">
      <span>Date</span><span>Matière</span><span>Tonnes</span><span>Prix / T HT</span><span>Montant HT</span><span></span>
    </div>
    {#each lignes as l, i (i)}
      <div class="ligne-saisie">
        <input type="date" aria-label="Date de la ligne {i + 1}" bind:value={l.date} />
        <input type="text" aria-label="Matière de la ligne {i + 1}" placeholder="CARTON" bind:value={l.matiere} />
        <input type="text" inputmode="decimal" aria-label="Tonnes de la ligne {i + 1}" bind:value={l.quantite} />
        <input type="text" inputmode="decimal" aria-label="Prix à la tonne de la ligne {i + 1}" bind:value={l.prix} />
        <input type="text" inputmode="decimal" aria-label="Montant de la ligne {i + 1}" bind:value={l.montant} />
        <button type="button" class="btn" disabled={lignes.length === 1} onclick={() => lignes.splice(i, 1)}>Retirer</button>
      </div>
    {/each}
  </div>
  <button type="button" class="btn ajout" onclick={() => lignes.push(vide())}>Ajouter une ligne</button>

  <Champ libelle="Note interne" bind:valeur={note} />
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  <div class="actions">
    <button type="submit" class="btn principal" disabled={enCours || !numero.trim()}>
      {enCours ? 'Enregistrement…' : 'Enregistrer'}
    </button>
    <button type="button" class="btn" onclick={onannule}>Annuler</button>
  </div>
</form>

<style>
  .form-appel {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    max-width: 880px;
  }
  .grille {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: var(--e4);
  }
  h2 {
    font-size: 22px;
    font-weight: 500;
  }
  h3 {
    font-size: 18px;
    font-weight: 500;
  }
  .entete,
  .ligne-saisie {
    display: grid;
    grid-template-columns: 150px minmax(120px, 1.4fr) 100px 120px 120px 90px;
    gap: var(--e2);
    align-items: center;
  }
  .entete {
    font-size: 14px;
    color: var(--muted);
    padding-bottom: 4px;
  }
  .lignes {
    display: flex;
    flex-direction: column;
    gap: var(--e2);
    overflow-x: auto;
    padding-bottom: 4px;
  }
  .ligne-saisie input {
    min-width: 0;
    height: 40px;
    font-size: 15px;
  }
  .ajout {
    align-self: flex-start;
  }
  .actions {
    display: flex;
    gap: var(--e3);
  }
  @media (max-width: 760px) {
    .entete {
      display: none;
    }
    .ligne-saisie {
      grid-template-columns: 1fr 1fr;
      padding: var(--e2);
      border-radius: var(--r2);
      box-shadow: 0 0 0 1px var(--line);
    }
  }
</style>
