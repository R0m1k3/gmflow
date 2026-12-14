<script lang="ts">
  // Factures émises (Facturation, réservé aux admins) : liste à gauche, facture ouverte (frise, fiche,
  // PDF) à droite. `?id=` = facture ouverte, `?nouvelle=1` = formulaire vide, `?filtre=` = statut.
  // « À envoyer » = émises pas encore parties : de là, l'envoi groupé et le journal d'envoi (la page
  // /facturation/envois, qui n'est plus dans le menu).
  import { goto } from '$app/navigation';
  import { untrack } from 'svelte';
  import { page } from '$app/state';
  import { api, message, requete } from '#lib/api.ts';
  import { societe } from '#lib/societe.svelte.ts';
  import { libelleNature, libelleStatut, tonStatut } from '#lib/facturation.ts';
  import { dateFr } from '#lib/ui/DocOutils.ts';
  import { session } from '#lib/session.svelte.ts';
  import type { ClientFacture, ResumeFactureEmise, SocieteEmettrice } from '#lib/types.ts';
  import Chargement from '#lib/ui/Chargement.svelte';
  import ErreurAction from '#lib/ui/ErreurAction.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import FactureFiche from '#lib/ui/FactureFiche.svelte';
  import Icone from '#lib/ui/Icone.svelte';
  import Montant from '#lib/ui/Montant.svelte';
  import Refus from '#lib/ui/RefusAdmin.svelte';
  import Vide from '#lib/ui/Vide.svelte';
  import Volets from '#lib/ui/Volets.svelte';

  const CHEMIN = '/facturation/factures';
  const FILTRES = [
    { v: 'toutes', l: 'Toutes' },
    { v: 'brouillon', l: 'Brouillons' },
    { v: 'emise', l: 'À envoyer' },
    { v: 'envoyee', l: 'Envoyées' },
    { v: 'payee', l: 'Payées' }
  ];

  let admin = $derived(session.moi?.role === 'admin');
  let tous = $state<ResumeFactureEmise[]>([]);
  let societes = $state<SocieteEmettrice[]>([]);
  let clients = $state<ClientFacture[]>([]);
  let charge = $state(false);
  let erreur = $state<unknown>(null);

  async function lire() {
    try {
      const [f, s, c] = await Promise.all([
        api.get<ResumeFactureEmise[]>(`/api/facturation/factures${requete({ societe_id: societe.id })}`),
        api.get<SocieteEmettrice[]>('/api/facturation/societes'),
        api.get<ClientFacture[]>('/api/facturation/clients')
      ]);
      tous = f;
      societes = s;
      clients = c;
      erreur = null;
    } catch (e) {
      erreur = e;
    }
    charge = true;
  }
  // Facturation séparée par société : la liste suit la société choisie en haut.
  $effect(() => {
    void societe.id;
    if (admin) void lire();
  });

  let q = $derived(page.url.searchParams);
  let idOuvert = $derived(Number(q.get('id')) || null);
  let nouvelle = $derived(q.get('nouvelle') === '1');
  let filtre = $derived(FILTRES.some((x) => x.v === q.get('filtre')) ? (q.get('filtre') as string) : 'toutes');
  let visibles = $derived(tous.filter((x) => filtre === 'toutes' || x.statut === filtre));
  let compte = (v: string) => (v === 'toutes' ? tous.length : tous.filter((x) => x.statut === v).length);

  const MOIS = new Intl.DateTimeFormat('fr-FR', { month: 'long', year: 'numeric' });
  let groupes = $derived.by(() => {
    const g: { titre: string; elements: ResumeFactureEmise[] }[] = [];
    for (const x of visibles) {
      const [a, m] = x.date_facture.split('-').map(Number);
      const t = MOIS.format(new Date(a, m - 1, 1));
      const titre = t.charAt(0).toUpperCase() + t.slice(1);
      const dernier = g[g.length - 1];
      if (dernier?.titre === titre) dernier.elements.push(x);
      else g.push({ titre, elements: [x] });
    }
    return g;
  });

  const lien = (id: number | null, f = filtre) => {
    const p = new URLSearchParams();
    if (f !== 'toutes') p.set('filtre', f);
    if (id) p.set('id', String(id));
    const s = p.toString();
    return s ? `${CHEMIN}?${s}` : CHEMIN;
  };
  const lienNouvelle = () => `${CHEMIN}?nouvelle=1`;
  const ouvrir = (id: number) => void goto(lien(id), { replaceState: false });
  const fermer = () => void goto(lien(null));
  // Autre société choisie : la facture ouverte (ou en création) était celle de l'ancienne société.
  let societeVue = societe.id;
  $effect(() => {
    const s = societe.id;
    if (s === societeVue) return;
    societeVue = s;
    if (untrack(() => idOuvert !== null || nouvelle)) fermer();
  });
</script>

<svelte:head><title>Factures émises · GMFlow</title></svelte:head>

{#if session.moi && !admin}
  <div class="page"><Refus /></div>
{:else}
  <Volets ouvert={!!idOuvert || nouvelle} libelleListe="Factures émises">
    {#snippet liste()}
      <div class="liste-h">
        <h1>Factures émises <span class="num">{tous.length}</span></h1>
        <a class="btn sm principal" href={lienNouvelle()}><Icone nom="plus" />Nouvelle</a>
      </div>
      <div class="seg seg-liste fa-seg" role="group" aria-label="Filtre">
        {#each FILTRES as x (x.v)}
          <a href={lien(null, x.v)} aria-current={filtre === x.v ? 'true' : undefined} data-sveltekit-replacestate>{x.l}{#if (x.v === 'brouillon' || x.v === 'emise') && compte(x.v)}{' '}<span class="num">{compte(x.v)}</span>{/if}</a>
        {/each}
      </div>
      <div class="liste-s">
        {#if erreur}<ErreurAction erreur={erreur} titre="Liste non chargée." onreessayer={() => void lire()} />{/if}
        {#if filtre === 'emise' && compte('emise') > 1}
          <p class="fa-groupe"><a class="btn sm" href="/facturation/envois#a-envoyer">Envoyer plusieurs factures d’un coup</a></p>
        {/if}
        {#if !charge}
          <Chargement texte="Chargement" />
        {:else if !visibles.length}
          <Vide compact icone="fichier" titre="Aucune facture" texte={tous.length ? 'Rien avec ce filtre.' : 'Créez la première avec « Nouvelle ».'} />
        {:else}
          {#each groupes as g (g.titre)}
            <div class="jour-h">{g.titre} <span class="num">{g.elements.length}</span></div>
            {#each g.elements as x (x.id)}
              <a class="ligne" class:cur={idOuvert === x.id} aria-current={idOuvert === x.id ? 'true' : undefined} href={lien(x.id)} data-id={x.id}>
                <div class="a">{x.client}</div>
                <div class="r"><Montant valeur={x.total_ttc} avoir={x.type === 'avoir'} /></div>
                <div class="b"><span class="num-d">{x.numero ?? 'Sans numéro'}</span> · {x.type === 'avoir' ? 'Avoir' : libelleNature(x.nature)}</div>
                <div class="r2 num">{dateFr(x.date_facture, true)}</div>
                <div class="c">
                  <Etiquette ton={tonStatut(x.statut)}>{libelleStatut(x.statut)}</Etiquette>
                  <span class="t2">{x.societe}</span>
                </div>
              </a>
            {/each}
          {/each}
        {/if}
        <p class="fa-pied"><a href="/facturation/envois#envois">Journal d’envoi</a></p>
      </div>
    {/snippet}
    {#snippet detail()}
      {#key idOuvert ?? 'nouvelle'}
        <FactureFiche id={idOuvert} {societes} {clients} retour={CHEMIN} onchange={() => void lire()} onouvrir={ouvrir} onferme={fermer} />
      {/key}
    {/snippet}
    {#snippet vide()}
      <Vide icone="fichier" titre="Choisissez une facture" texte="Cliquez sur une ligne pour voir la facture et son PDF, ou créez un brouillon." />
    {/snippet}
  </Volets>
{/if}

<style>
  /* cinq filtres dans une liste étroite : ils passent à la ligne plutôt que de défiler */
  .fa-groupe {
    padding: var(--e3) var(--e4) 0;
  }
  .fa-pied {
    padding: var(--e4) var(--e4) var(--e5);
    font-size: 15px;
  }
  .fa-seg {
    flex-wrap: wrap;
    overflow: visible;
    height: auto;
  }
</style>
