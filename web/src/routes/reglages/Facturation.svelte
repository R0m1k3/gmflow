<script lang="ts">
  // Réglages > Facturation : une carte par société, avec ses onglets (coordonnées légales, numérotation).
  // Lots suivants : ajouter un onglet = un composant dans `facturation/` (props `societe`, `onchange`)
  // et une ligne dans ONGLETS (envoi des factures, appels TTM, contrats RTMP).
  import type { Component } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api, message } from '#lib/api.ts';
  import { entreeDe } from '#lib/facturation.ts';
  import type { SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Chargement from '#lib/ui/Chargement.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import Vide from '#lib/ui/Vide.svelte';
  import TarifsPalettes from '#lib/ui/TarifsPalettes.svelte';
  import SoldeTtm from '#lib/ui/ttm/SoldeTtm.svelte';
  import TarifsTtm from '#lib/ui/ttm/TarifsTtm.svelte';
  import Contrats from './facturation/ContratsRtmp.svelte';
  import Coordonnees from './facturation/Coordonnees.svelte';
  import Numerotation from './facturation/Numerotation.svelte';

  type PropsOnglet = { societe: SocieteEmettrice; onchange: () => Promise<void> };
  const ONGLETS: { cle: string; titre: string; composant: Component<PropsOnglet> }[] = [
    { cle: 'coordonnees', titre: 'Coordonnées légales', composant: Coordonnees },
    { cle: 'numerotation', titre: 'Numérotation', composant: Numerotation },
    { cle: 'contrats', titre: 'Contrats RTMP', composant: Contrats }
  ];

  // Rachat TTM : tarifs et solde (venus de la page Appels TTM) ; `?ttm=solde` ouvre le solde.
  let vueTtm = $state<'tarifs' | 'solde'>(page.url.searchParams.get('ttm') === 'solde' ? 'solde' : 'tarifs');

  let societes = $state<SocieteEmettrice[]>([]);
  let charge = $state(false);
  let erreur = $state('');
  let choix = $state<Record<number, string>>({});

  async function lire() {
    try {
      societes = await api.get<SocieteEmettrice[]>('/api/facturation/societes');
      erreur = '';
    } catch (e) {
      erreur = message(e);
    }
    charge = true;
  }
  $effect(() => {
    void lire();
  });

  let visibles = $derived(societes.filter((s) => !s.archivee));
  const annee = new Date().getFullYear();
  const dernierDe = (s: SocieteEmettrice) => s.compteurs.find((c) => c.annee === annee)?.dernier;

  async function activer(s: SocieteEmettrice) {
    try {
      await api.put(`/api/facturation/societes/${s.id}`, entreeDe(s, { emettrice: true }));
      await lire();
    } catch (e) {
      erreur = message(e);
    }
  }
</script>

<section class="sujet" id="facturation">
  <div class="sujet-h"><h2>Facturation</h2></div>
  <p class="lead">Sociétés qui émettent des factures. Le dernier numéro reprend la suite de Dolibarr ; la raison sociale, le SIRET et la TVA se règlent dans Sociétés.</p>
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if !charge}
    <Chargement texte="Chargement" />
  {:else if !visibles.length}
    <Vide compact icone="batiment" titre="Aucune société" texte="Ajoutez d’abord une société dans Sociétés." />
  {/if}

  {#each visibles as s (s.id)}
    {@const cle = choix[s.id] ?? ONGLETS[0].cle}
    {@const Onglet = (ONGLETS.find((o) => o.cle === cle) ?? ONGLETS[0]).composant}
    <article class="fs-carte" aria-label={s.raison_sociale}>
      <header>
        <h3>{s.raison_sociale}</h3>
        {#if s.holding}<Etiquette ton="info">holding</Etiquette>{/if}
        {#if s.emettrice}<Etiquette ton="ok">émettrice</Etiquette>{/if}
        <span class="sp"></span>
        {#if s.emettrice}
          <span class="t2 num">{dernierDe(s) !== undefined ? `dernier n° ${dernierDe(s)}` : 'compteur à régler'}</span>
        {:else}
          <button type="button" class="btn sm" onclick={() => activer(s)}>Émettre des factures</button>
        {/if}
      </header>
      {#if s.emettrice}
        {#if ONGLETS.length > 1}
          <div class="seg fs-onglets" role="tablist" aria-label="Réglages de {s.raison_sociale}">
            {#each ONGLETS as o (o.cle)}
              <button type="button" role="tab" aria-selected={cle === o.cle} aria-current={cle === o.cle ? 'true' : undefined} onclick={() => (choix[s.id] = o.cle)}>{o.titre}</button>
            {/each}
          </div>
        {/if}
        <Onglet societe={s} onchange={lire} />
      {:else}
        <p class="t2">Cette société n’émet pas de factures.</p>
      {/if}
    </article>
  {/each}
</section>

<section class="sujet" id="rachat-ttm">
  <div class="sujet-h"><h2>Rachat TTM</h2></div>
  <p class="lead">Les tarifs de rachat du carton et du plastique, et le solde collecte / rachat de chaque mois.</p>
  <div class="seg fs-onglets" role="tablist" aria-label="Rachat TTM">
    <button type="button" role="tab" aria-selected={vueTtm === 'tarifs'} aria-current={vueTtm === 'tarifs' ? 'true' : undefined} onclick={() => (vueTtm = 'tarifs')}>Tarifs</button>
    <button type="button" role="tab" aria-selected={vueTtm === 'solde'} aria-current={vueTtm === 'solde' ? 'true' : undefined} onclick={() => (vueTtm = 'solde')}>Solde</button>
  </div>
  {#if vueTtm === 'solde'}
    <SoldeTtm onappels={(m) => void goto(`/facturation/appels-ttm?mois=${m}`)} />
  {:else}
    <TarifsTtm />
  {/if}
</section>

<section class="sujet" id="palettes-bmb">
  <div class="sujet-h"><h2>Palettes BMB</h2></div>
  <p class="lead">Le prix HT auquel BMB rachète chaque palette. Un nouveau prix ne change pas les factures déjà créées.</p>
  <TarifsPalettes />
</section>

<style>
  .fs-carte {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    padding: var(--e5);
    border: 1px solid var(--line);
    border-radius: var(--r3);
    background: var(--white);
  }
  .fs-carte header {
    display: flex;
    align-items: center;
    gap: var(--e3);
    flex-wrap: wrap;
  }
  .fs-carte h3 {
    margin: 0;
    font-size: 19px;
    font-weight: 600;
  }
  .fs-carte p {
    margin: 0;
  }
  .fs-onglets {
    align-self: flex-start;
  }
</style>
