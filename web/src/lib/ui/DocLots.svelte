<script lang="ts">
  // Bloc « Lots » d'une fiche BL ou facture (option B du 2026-12-04) : une ligne par lot de la trame,
  // « Créer | Ne pas créer », les composants (T1 = le plus petit) en dépliant la ligne, corrigeables.
  // Endpoints /api/documents/{id}/lots. Rien n'est affiché quand la pièce n'a pas de lot.
  import type { EnfantLot, LotPiece } from '#lib/types.ts';
  import { api, message } from '#lib/api.ts';
  import { ecrireMontant, lireMontant } from './DocOutils.ts';
  import Etiquette from './Etiquette.svelte';
  import Icone from './Icone.svelte';
  import { aDecider, codesLus, connuSimple, decidable, enfantVide, estDelote, etatDecision, phraseTotal, sousTexte } from './lotsOutils.ts';

  let {
    id,
    cle = '',
    onchange,
    onerreur
  }: {
    id: number;
    /** Change quand la recherche au magasin est refaite : la liste est rechargée (vide : pas encore). */
    cle?: string;
    /** Une décision a changé : le bloc Export Phénix se recharge (lots à décider, trame prête). */
    onchange: () => void;
    onerreur: (m: string) => void;
  } = $props();

  type Saisie = { gencod: string; designation: string | null; pa: string; pv: string };

  let lots = $state<LotPiece[]>([]);
  let ouverts = $state<Record<number, boolean>>({});
  /** Composants modifiés et pas encore enregistrés, par ligne du lot. */
  let brouillons = $state<Record<number, Saisie[]>>({});
  let occupe = $state<number | 'tout' | null>(null);
  /** Refus d'une décision, affiché sur la ligne du lot (le bandeau de la fiche est hors de vue). */
  let refus = $state<Record<number, string>>({});

  async function charger() {
    lots = await api.get<LotPiece[]>(`/api/documents/${id}/lots`);
    brouillons = {};
    refus = {};
    // Lot nouveau dont les composants n'ont pas pu être lus : ouvert, il faut les saisir.
    for (const l of lots) if (aDecider(l) && l.enfants.length === 0) ouverts[l.ligne_id] = true;
  }

  $effect(() => {
    void id;
    // Pas de clé : recherche au magasin pas encore connue ou en cours, la liste attend.
    if (!cle) return;
    charger().catch((e) => onerreur(message(e)));
  });

  const versSaisie = (e: EnfantLot): Saisie => ({
    gencod: e.gencod ?? '',
    designation: e.designation,
    pa: ecrireMontant(e.prix_achat_ht),
    pv: ecrireMontant(e.pv_conseille)
  });

  function saisies(l: LotPiece): Saisie[] {
    return brouillons[l.ligne_id] ?? l.enfants.map(versSaisie);
  }

  function modifier(l: LotPiece, f: (s: Saisie[]) => void) {
    const s = saisies(l).map((x) => ({ ...x }));
    f(s);
    brouillons[l.ligne_id] = s;
  }

  function annulerModifs(l: LotPiece) {
    delete brouillons[l.ligne_id];
  }

  /** Composants saisis, lus ; une erreur nomme le composant illisible. */
  function versEnfants(s: Saisie[]): EnfantLot[] {
    return s.map((x, i) => {
      const pa = lireMontant(x.pa);
      const pv = lireMontant(x.pv);
      if (Number.isNaN(pa) || (pa !== null && pa < 0)) throw new Error(`PA de T${i + 1} illisible`);
      if (Number.isNaN(pv)) throw new Error(`PV conseillé de T${i + 1} illisible`);
      const g = x.gencod.replace(/\s/g, '');
      return { gencod: g || null, designation: x.designation, prix_achat_ht: pa, pv_conseille: pv };
    });
  }

  function total(l: LotPiece) {
    const pa = saisies(l).map((x) => {
      const v = lireMontant(x.pa);
      return { prix_achat_ht: v === null || Number.isNaN(v) ? null : v };
    });
    return phraseTotal(pa, l.prix_achat_ht);
  }

  async function envoyer(l: LotPiece, creer: boolean) {
    const brouillon = brouillons[l.ligne_id];
    const enfants = creer && brouillon ? versEnfants(brouillon) : null;
    if (creer && (enfants ?? l.enfants).length < 2) {
      ouverts[l.ligne_id] = true;
      throw new Error(`${l.designation ?? 'Lot'} : saisir au moins deux composants pour le ${connuSimple(l) ? 'déloter' : 'créer'}`);
    }
    lots = await api.put<LotPiece[]>(`/api/documents/${id}/lots/${l.ligne_id}`, { creer, enfants });
    delete brouillons[l.ligne_id];
  }

  async function agir(l: LotPiece, f: () => Promise<void>) {
    occupe = l.ligne_id;
    delete refus[l.ligne_id];
    // La ligne reste sous les yeux : un délotage annulé ne la replie pas avec les autres.
    if (connuSimple(l)) voirConnus = true;
    try {
      await f();
      onchange();
    } catch (e) {
      refus[l.ligne_id] = message(e);
    } finally {
      occupe = null;
    }
  }

  /** Efface la décision : lot nouveau « à décider », article connu de nouveau non déloté. */
  function annuler(l: LotPiece) {
    return agir(l, async () => {
      lots = await api.del<LotPiece[]>(`/api/documents/${id}/lots/${l.ligne_id}`);
      delete brouillons[l.ligne_id];
    });
  }

  function decider(l: LotPiece, creer: boolean) {
    // « Créer | Ne pas créer » : le choix déjà fait, cliqué de nouveau, remet le lot « à décider ».
    if (l.creer === creer && !brouillons[l.ligne_id]) return annuler(l);
    return agir(l, () => envoyer(l, creer));
  }

  /** Lots à décider dont les composants sont connus : « Tout créer » les crée d'un clic. */
  let creables = $derived(lots.filter((l) => aDecider(l) && saisies(l).length >= 2));
  let nbADecider = $derived(lots.filter(aDecider).length);
  /** Connus du magasin comme un seul article : repliés en fin de bloc, sauf ceux délotés. */
  let connus = $derived(lots.filter(connuSimple));
  let autres = $derived(lots.filter((l) => !connuSimple(l)));
  let voirConnus = $state(false);
  let connusVisibles = $derived(voirConnus ? connus : connus.filter((l) => l.creer === true));
  let nbConnusDelotes = $derived(connus.filter(estDelote).length);

  async function toutCreer() {
    occupe = 'tout';
    try {
      for (const l of creables) await envoyer(l, true);
      onchange();
    } catch (e) {
      onerreur(message(e));
      onchange();
    } finally {
      occupe = null;
    }
  }
</script>

{#if lots.length}
  <div class="carte-fiche lots">
    <div class="tete-carte">
      <h3 class="titre-carte">
        Lots
        {#if nbADecider}<Etiquette ton="alerte">{nbADecider} à décider</Etiquette>{:else if lots.some((l) => l.etat === 'nouveau')}<Etiquette ton="ok">tout est décidé</Etiquette>{/if}
      </h3>
      {#if creables.length}
        <button type="button" class="btn sm" disabled={occupe !== null} onclick={toutCreer}>Tout créer</button>
      {/if}
    </div>

    {#each autres as l (l.ligne_id)}{@render ligneLot(l)}{/each}
    {#if connus.length}
      <div class="lot connus">
        <button type="button" class="tete" aria-expanded={voirConnus} onclick={() => (voirConnus = !voirConnus)}>
          <Icone nom={voirConnus ? 'bas' : 'droite'} class="chevron" />
          <span class="txt"><b>{connus.length} article{connus.length > 1 ? 's' : ''} connu{connus.length > 1 ? 's' : ''} du magasin</b><span class="sous">vendu{connus.length > 1 ? 's' : ''} tel{connus.length > 1 ? 's' : ''} quel{connus.length > 1 ? 's' : ''}, sauf ceux que vous délotez</span></span>
        </button>
        <span class="decision"><Etiquette ton={nbConnusDelotes ? 'ok' : 'neutre'}>{nbConnusDelotes ? `${nbConnusDelotes} déloté${nbConnusDelotes > 1 ? 's' : ''}` : 'aucun déloté'}</Etiquette></span>
      </div>
      {#each connusVisibles as l (l.ligne_id)}{@render ligneLot(l)}{/each}
    {/if}
    {#if lots.some(estDelote)}
      <p class="pied">Le délotage est écrit dans la trame BO Phénix ci-dessous : le magasin aura les composants une fois la trame importée.</p>
    {/if}
  </div>
{/if}

{#snippet ligneLot(l: LotPiece)}
      {@const ouvert = decidable(l) && !!ouverts[l.ligne_id]}
      {@const s = saisies(l)}
      <div class="lot">
        {#if decidable(l)}
          <button type="button" class="tete" aria-expanded={ouvert} onclick={() => (ouverts[l.ligne_id] = !ouvert)}>
            <Icone nom={ouvert ? 'bas' : 'droite'} class="chevron" />
            <span class="txt"><b>{l.designation ?? l.reference ?? `Ligne ${l.rang + 1}`}</b>{#if codesLus(l)}<span class="sous codes num">{codesLus(l)}</span>{/if}<span class="sous">{sousTexte(l, id)}</span></span>
          </button>
          {@const e = etatDecision(l)}
          <span class="decision">
            <span aria-live="polite"><Etiquette ton={e.ton}>{#if e.ton === 'ok'}<Icone nom="coche" />{/if}{e.texte}</Etiquette></span>
            {#if connuSimple(l)}
              {#if l.creer === true}
                <button type="button" class="btn sm" class:en-cours={occupe === l.ligne_id} disabled={occupe !== null} onclick={() => annuler(l)}>Annuler le délotage</button>
              {:else}
                <button type="button" class="btn sm" class:en-cours={occupe === l.ligne_id} disabled={occupe !== null} onclick={() => decider(l, true)}>Déloter</button>
              {/if}
            {:else}
              <span class="choix" role="group" aria-label="Décision pour ce lot">
                <button type="button" aria-pressed={l.creer === true} disabled={occupe !== null} onclick={() => decider(l, true)}>Créer</button>
                <button type="button" aria-pressed={l.creer === false} disabled={occupe !== null} onclick={() => decider(l, false)}>Ne pas créer</button>
              </span>
            {/if}
          </span>
        {:else}
          <span class="tete fixe">
            <span class="txt"><b>{l.designation ?? l.reference ?? `Ligne ${l.rang + 1}`}</b>{#if codesLus(l)}<span class="sous codes num">{codesLus(l)}</span>{/if}<span class="sous">{sousTexte(l, id)}</span></span>
          </span>
          <span class="etiq-fixe">{l.etat === 'existe' ? 'existe' : 'identique'}</span>
        {/if}

        {#if refus[l.ligne_id]}<p class="refus" role="alert">{refus[l.ligne_id]}</p>{/if}

        {#if ouvert}
          {@const t = total(l)}
          {@const libre = l.origine !== 'fournisseur'}
          <div class="depli">
            {#if s.length}
              <table class="comp">
                <thead><tr><th></th><th>Gencod</th><th class="n">PA</th><th class="n">PV conseillé</th><th></th></tr></thead>
                <tbody>
                  {#each s as c, i (i)}
                    <tr>
                      <td class="taille">T{i + 1}</td>
                      <td>
                        {#if libre || i >= l.enfants.length}
                          <input class="gencod num" inputmode="numeric" aria-label="Gencod de T{i + 1}" value={c.gencod} oninput={(e) => modifier(l, (x) => (x[i].gencod = e.currentTarget.value))} />
                        {:else}
                          <span class="num">{c.gencod || '—'}</span>
                        {/if}
                      </td>
                      <td class="n"><input class="prix num" inputmode="decimal" aria-label="PA de T{i + 1}" value={c.pa} oninput={(e) => modifier(l, (x) => (x[i].pa = e.currentTarget.value))} /></td>
                      <td class="n"><input class="prix num" inputmode="decimal" aria-label="PV conseillé de T{i + 1}" value={c.pv} oninput={(e) => modifier(l, (x) => (x[i].pv = e.currentTarget.value))} /></td>
                      <td class="n">
                        {#if s.length > 2 && (libre || i >= l.enfants.length)}
                          <button type="button" class="retirer" title="Retirer T{i + 1}" aria-label="Retirer T{i + 1}" onclick={() => modifier(l, (x) => x.splice(i, 1))}><Icone nom="fermer" /></button>
                        {/if}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <p class="sous a-saisir">Composants pas lus sur le BL : les ajouter, du plus petit (T1) au plus grand.</p>
            {/if}
            <p class="pied">
              {#if s.length}<span class:ecart={t.ecart}>{t.texte}</span>{/if}
              <button type="button" class="btn-lien" onclick={() => modifier(l, (x) => x.push(versSaisie(enfantVide())))}>Ajouter un composant</button>
            </p>
            {#if brouillons[l.ligne_id]}
              <p class="pied">
                <button type="button" class="btn sm principal" disabled={occupe !== null} onclick={() => decider(l, true)}>{connuSimple(l) ? (l.creer === true ? 'Enregistrer ces composants' : 'Déloter avec ces composants') : 'Créer avec ces composants'}</button>
                <button type="button" class="btn-lien" onclick={() => annulerModifs(l)}>Annuler les modifications</button>
              </p>
            {/if}
          </div>
        {/if}
      </div>
{/snippet}

<style>
  .tete-carte {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--e2);
    margin: 0 0 var(--e1);
  }
  .tete-carte .titre-carte {
    display: flex;
    align-items: center;
    gap: var(--e2);
    margin: 0;
    font-size: 16px;
    font-weight: 650;
  }
  .lot {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 10px;
    padding: 8px 0;
    border-bottom: 1px solid var(--line);
  }
  .lot:last-child {
    border-bottom: 0;
  }
  .tete {
    flex: 1 1 260px;
    min-width: 0;
    display: flex;
    align-items: flex-start;
    gap: 6px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .tete.fixe {
    cursor: default;
    padding-left: 24px;
  }
  .tete :global(.chevron) {
    flex: none;
    margin-top: 3px;
    color: var(--text2);
  }
  .tete:hover b {
    text-decoration: underline;
  }
  .txt {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .sous {
    font-size: 14px;
    color: var(--text2);
  }
  .decision {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: 4px 10px;
    margin-left: auto;
  }
  .refus {
    flex: 1 1 100%;
    margin: 0;
    padding-left: 24px;
    font-size: 14px;
    color: var(--err-ink);
  }
  .choix {
    display: inline-flex;
    flex: none;
    border: 1px solid var(--line);
    border-radius: 10px;
    overflow: hidden;
  }
  .choix button {
    min-height: 32px;
    padding: 0 10px;
    border: 0;
    background: var(--white);
    color: var(--text);
    font: inherit;
    font-size: 14px;
  }
  .choix button + button {
    border-left: 1px solid var(--line);
  }
  .choix button:hover:not([aria-pressed='true']) {
    background: var(--sunk);
  }
  .choix button[aria-pressed='true'] {
    background: var(--accent);
    color: #fff;
    font-weight: 600;
  }
  .choix button:disabled {
    cursor: progress;
  }
  .etiq-fixe {
    flex: none;
    margin-left: auto;
    padding: 1px 8px;
    border-radius: var(--r-etiq);
    background: var(--sunk);
    font-size: 14px;
    color: var(--text2);
    white-space: nowrap;
  }
  .depli {
    flex: 1 1 100%;
    background: var(--bg);
    border-radius: 10px;
    padding: 6px 10px;
    margin-top: 2px;
  }
  table.comp {
    width: 100%;
    border-collapse: collapse;
    font-size: 15px;
  }
  .comp th,
  .comp td {
    padding: 3px 6px;
    border-bottom: 1px solid var(--line);
    text-align: left;
  }
  .comp th {
    font-size: 14px;
    font-weight: 600;
    color: var(--text2);
  }
  .comp .n {
    text-align: right;
  }
  .taille {
    font-weight: 600;
  }
  .comp input {
    height: 32px;
    padding: 0 6px;
    font-size: 15px;
    border-radius: 6px;
  }
  input.prix {
    width: 5.5em;
    text-align: right;
  }
  input.gencod {
    width: 10.5em;
  }
  .retirer {
    display: inline-flex;
    padding: 4px;
    border: 0;
    border-radius: 6px;
    background: none;
    color: var(--text2);
  }
  .retirer:hover {
    background: var(--sunk);
    color: var(--text);
  }
  .pied {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px var(--e2);
    margin: 6px 0 0;
    font-size: 14px;
    color: var(--text2);
  }
  .pied .ecart {
    color: var(--warn-ink);
    font-weight: 600;
  }
  .a-saisir {
    margin: 2px 0 0;
  }
  @media (max-width: 767px) {
    .choix button {
      min-height: 44px;
    }
    .comp input {
      height: 40px;
    }
    input.gencod {
      width: 8.5em;
    }
  }
</style>
