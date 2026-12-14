<script lang="ts">
  // Facturation > Appels TTM (administrateurs) : les appels à facture de TTM Environnement (rachat du
  // carton et du plastique), la facture de rachat à en tirer, le solde collecte / rachat et les tarifs.
  // Liste à gauche (dépôt de PDF, filtres, recherche), appel ouvert à droite par `?fiche=ID`.
  import { goto } from '$app/navigation';
  import { untrack } from 'svelte';
  import { page } from '$app/state';
  import { raccourcis } from '#lib/clavier.ts';
  import { jourListeDe as dateCourte } from '#lib/format.ts';
  import { nomCourtSociete } from '#lib/libelles.ts';
  import { session } from '#lib/session.svelte.ts';
  import { societe } from '#lib/societe.svelte.ts';
  import type { FicheAppelTtm, ResumeAppelTtm } from '#lib/types.ts';
  import AppelDepot from '#lib/ui/ttm/AppelDepot.svelte';
  import AppelFiche from '#lib/ui/ttm/AppelFiche.svelte';
  import AppelFormulaire from '#lib/ui/ttm/AppelFormulaire.svelte';
  import SoldeTtm from '#lib/ui/ttm/SoldeTtm.svelte';
  import TarifsTtm from '#lib/ui/ttm/TarifsTtm.svelte';
  import { appelsTtm, ETATS, FILTRES } from '#lib/ui/ttm/ttm.ts';
  import Chargement from '#lib/ui/Chargement.svelte';
  import ErreurAction from '#lib/ui/ErreurAction.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import Icone from '#lib/ui/Icone.svelte';
  import Kbd from '#lib/ui/Kbd.svelte';
  import Montant from '#lib/ui/Montant.svelte';
  import Vide from '#lib/ui/Vide.svelte';
  import Volets from '#lib/ui/Volets.svelte';

  type Vue = 'appels' | 'solde' | 'tarifs';
  let admin = $derived(session.moi?.role === 'admin');
  let vue = $derived.by<Vue>(() => {
    const v = page.url.searchParams.get('vue');
    return v === 'solde' || v === 'tarifs' ? v : 'appels';
  });
  let filtre = $derived(page.url.searchParams.get('filtre') ?? 'a_facturer');
  let mois = $derived(page.url.searchParams.get('mois'));
  let fiche = $derived(page.url.searchParams.get('fiche'));
  let nouveau = $derived(fiche === 'nouveau');
  let idOuvert = $derived(fiche && /^\d+$/.test(fiche) ? Number(fiche) : null);

  let q = $state('');
  let qActif = $state('');
  $effect(() => {
    const v = q.trim();
    const t = setTimeout(() => (qActif = v), 200);
    return () => clearTimeout(t);
  });

  let lignes = $state<ResumeAppelTtm[]>([]);
  let charge = $state(false);
  let erreur = $state<unknown>(null);
  let ouverte = $state<FicheAppelTtm | null>(null);
  let erreurFiche = $state<unknown>(null);

  function aller(params: Record<string, string | null>) {
    const u = new URL(page.url.href);
    for (const [k, v] of Object.entries(params)) {
      if (v === null) u.searchParams.delete(k);
      else u.searchParams.set(k, v);
    }
    void goto(`${u.pathname}${u.search}`, { replaceState: true, keepFocus: true, noScroll: true } as Parameters<typeof goto>[1]);
  }
  const ouvrir = (id: number | 'nouveau' | null) => aller({ fiche: id === null ? null : String(id) });

  async function charger() {
    erreur = null;
    try {
      lignes = await appelsTtm.liste({
        etat: filtre === 'tous' ? null : filtre,
        societe_id: admin ? societe.id : null,
        mois,
        q: qActif
      });
    } catch (x) {
      erreur = x;
    } finally {
      charge = true;
    }
  }
  $effect(() => {
    if (!admin || vue !== 'appels') return;
    void filtre;
    void mois;
    void qActif;
    void societe.id;
    void charger();
  });

  async function chargerFiche(id: number) {
    erreurFiche = null;
    try {
      ouverte = await appelsTtm.fiche(id);
    } catch (x) {
      ouverte = null;
      erreurFiche = x;
    }
  }
  $effect(() => {
    if (idOuvert === null) {
      ouverte = null;
      return;
    }
    void chargerFiche(idOuvert);
  });

  // Facturation séparée par société : un appel d'une autre société que celle choisie en haut se
  // ferme (changement de société, lien ou adresse gardés d'avant).
  $effect(() => {
    const s = societe.id;
    if (s !== null && ouverte?.societe_id != null && ouverte.societe_id !== s) untrack(() => ouvrir(null));
  });

  /** L'appel a changé (facture créée, statut, correction) : la fiche et la liste suivent. */
  function change(f: FicheAppelTtm) {
    ouverte = f;
    void charger();
  }

  let indice = $derived(idOuvert === null ? -1 : lignes.findIndex((l) => l.id === idOuvert));
  function voisin(sens: 1 | -1) {
    const s = lignes[indice + sens];
    if (s) ouvrir(s.id);
  }

  $effect(() =>
    raccourcis({
      j: () => voisin(1),
      k: () => voisin(-1),
      Escape: () => {
        if (idOuvert !== null || nouveau) ouvrir(null);
        else return false;
      }
    })
  );
</script>

<svelte:head><title>Appels TTM · GMFlow</title></svelte:head>

{#snippet onglets()}
  <div class="seg seg-liste" role="group" aria-label="Vue">
    <button type="button" aria-pressed={vue === 'appels'} onclick={() => aller({ vue: null, fiche: null })}>Appels</button>
    <button type="button" aria-pressed={vue === 'solde'} onclick={() => aller({ vue: 'solde', fiche: null })}>Solde</button>
    <button type="button" aria-pressed={vue === 'tarifs'} onclick={() => aller({ vue: 'tarifs', fiche: null })}>Tarifs</button>
  </div>
{/snippet}

{#if !admin}
  <div class="page">
    <Vide titre="Réservé aux administrateurs" texte="Les appels TTM et le rachat se gèrent depuis un compte administrateur." icone="info" />
  </div>
{:else if vue !== 'appels'}
  <div class="page ttm">
    <div class="page-h"><h1>Rachat TTM</h1></div>
    <div class="onglets-page">{@render onglets()}</div>
    {#if vue === 'solde'}
      <SoldeTtm onappels={(m) => aller({ vue: null, mois: m, filtre: 'a_facturer', fiche: null })} />
    {:else}
      <TarifsTtm />
    {/if}
  </div>
{:else}
  <Volets ouvert={idOuvert !== null || nouveau} libelleListe="Appels TTM" largeur={380}>
    {#snippet liste()}
      <div class="liste-h">
        <h1>Appels TTM {#if charge}<span class="num">{lignes.length}</span>{/if}</h1>
        {#if admin && societe.courante}<span class="muted petit societe-nom">{nomCourtSociete(societe.courante.raison_sociale)}</span>{/if}
        <button type="button" class="btn nouveau" aria-pressed={nouveau} onclick={() => ouvrir('nouveau')}>Ajouter</button>
      </div>
      {@render onglets()}
      <div class="liste-s">
        <AppelDepot onlu={() => charger()} onouvre={(id) => ouvrir(id)} />
        <label class="recherche">
          <span class="sr">Filtrer les appels</span>
          <Icone nom="chercher" />
          <input type="search" placeholder="N° d'appel, matière, société" bind:value={q} autocomplete="off" />
        </label>
        <div class="seg seg-liste" role="group" aria-label="Filtrer">
          {#each FILTRES as f (f.cle)}
            <button type="button" aria-pressed={filtre === f.cle} onclick={() => aller({ filtre: f.cle === 'a_facturer' ? null : f.cle })}>
              {f.libelle}
            </button>
          {/each}
        </div>
        {#if mois}
          <p class="mois-filtre">
            Mois {mois} <button type="button" class="lien" onclick={() => aller({ mois: null })}>Tous les mois</button>
          </p>
        {/if}
        {#if erreur}
          <ErreurAction {erreur} titre="Liste non chargée." onreessayer={() => charger()} />
        {:else if !charge}
          <Chargement />
        {:else if !lignes.length}
          <Vide
            titre="Aucun appel ici"
            texte={filtre === 'a_facturer' ? 'Rien à facturer pour le moment : déposez un PDF ou ajoutez un appel à la main.' : 'Aucun appel ne correspond à ce filtre.'}
            compact
          />
        {/if}
        <div class="tuiles">
          {#each lignes as l (l.id)}
            {@const e = ETATS[l.etat] ?? { libelle: l.etat, ton: 'neutre' as const }}
            <a
              class="ligne tuile"
              href="/facturation/appels-ttm?fiche={l.id}{filtre === 'a_facturer' ? '' : `&filtre=${filtre}`}"
              aria-current={l.id === idOuvert ? 'true' : undefined}
              data-sveltekit-reset="false"
            >
              <div class="a">Appel <span class="num">{l.numero}</span></div>
              <div class="r date num">{l.date_appel ? dateCourte(l.date_appel) : '—'}</div>
              <div class="b">
                {l.matieres.join(', ') || 'Aucune matière'} · <Montant valeur={l.total_ht} />
              </div>
              <div class="c">
                <Etiquette ton={e.ton}>{e.libelle}</Etiquette>
                {#if l.bloquantes}<Etiquette ton="erreur">{l.bloquantes} à corriger</Etiquette>{/if}
                {#if l.avertissements}<Etiquette ton="alerte">{l.avertissements} à relire</Etiquette>{/if}
                {#if l.societe}<span class="muted petit">{nomCourtSociete(l.societe)}</span>{/if}
              </div>
            </a>
          {/each}
        </div>
      </div>
    {/snippet}
    {#snippet detail()}
      <div class="volet-h">
        <a class="retour tel-seul" href="/facturation/appels-ttm"><Icone nom="gauche" />Appels TTM</a>
        {#if indice >= 0}
          <span class="pos large-seul"><span class="num">{indice + 1}</span> sur <span class="num">{lignes.length}</span></span>
        {/if}
        <span class="sp"></span>
        <button type="button" class="btn-h" onclick={() => ouvrir(null)}>Fermer <Kbd t="Escape" /></button>
      </div>
      <div class="volet-b">
        <div class="contenu-ttm">
          {#if nouveau}
            <AppelFormulaire
              onenregistre={(f) => {
                void charger();
                ouvrir(f.id);
              }}
              onannule={() => ouvrir(null)}
            />
          {:else if erreurFiche}
            <ErreurAction erreur={erreurFiche} titre="Appel non chargé." onreessayer={() => idOuvert !== null && chargerFiche(idOuvert)} />
          {:else if ouverte}
            {#key ouverte.id}
              <AppelFiche fiche={ouverte} onchange={change} />
            {/key}
          {:else}
            <Chargement />
          {/if}
        </div>
      </div>
    {/snippet}
    {#snippet vide()}
      <Vide titre="Choisissez un appel" texte="Il s'ouvre ici avec son PDF, ses contrôles et le bouton « Créer la facture »." icone="info" />
    {/snippet}
  </Volets>
{/if}

<style>
  .ttm {
    max-width: 1120px;
  }
  .page-h h1 {
    font-size: 26px;
    font-weight: 500;
  }
  .onglets-page {
    margin: var(--e3) 0 var(--e6);
    max-width: 420px;
  }
  .liste-h {
    align-items: center;
  }
  .societe-nom {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nouveau {
    height: 36px;
    flex: none;
  }
  .recherche {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 40px;
    margin: var(--e3);
    padding: 0 12px;
    border: 1px solid var(--line);
    border-radius: var(--r2);
    background: var(--white);
    color: var(--muted);
  }
  .recherche input {
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0;
    border: 0;
    outline: none;
    background: transparent;
    box-shadow: none;
    font-size: 15px;
    color: var(--text);
  }
  .tuiles {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .tuile {
    row-gap: 4px;
  }
  .tuile .date {
    font-size: 14px;
    color: var(--text2);
  }
  .tuile .b {
    font-size: 15px;
  }
  .tuile .c {
    margin-top: 0;
    gap: 4px;
    flex-wrap: wrap;
  }
  .mois-filtre {
    margin: 0 var(--e3) var(--e2);
    font-size: 15px;
  }
  .lien {
    border: 0;
    background: none;
    padding: 0;
    font-size: 15px;
    color: var(--accent);
    text-decoration: underline;
    cursor: pointer;
  }
  .btn-h {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 36px;
    padding: 0 12px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--text2);
    font-size: 15px;
  }
  .btn-h:hover {
    background: var(--pane);
    color: var(--text);
  }
  .volet-h {
    padding: 0 32px;
  }
  .contenu-ttm {
    padding: 32px;
  }
  @media (max-width: 760px) {
    .volet-h {
      padding: 0 var(--e3) 0 var(--e4);
    }
    .contenu-ttm {
      padding: var(--e5) var(--e4) var(--e8);
    }
  }
</style>
