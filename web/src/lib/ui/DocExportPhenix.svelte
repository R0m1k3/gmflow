<script lang="ts" module>
  import type { EtatExportPhenix } from '#lib/types.ts';

  /** Résumé du bloc replié : « 12 lignes, 2 lots dont 1 à décider, 3 alertes ». */
  export function resumeExport(e: EtatExportPhenix | null): string {
    if (!e) return '';
    if (e.en_cours) return 'recherche au magasin en cours';
    if (e.erreur) return 'recherche au magasin en échec';
    const m = [`${e.lignes} ligne${e.lignes > 1 ? 's' : ''}`];
    if (e.lots) m.push(`${e.lots} lot${e.lots > 1 ? 's' : ''}${e.lots_a_decider ? ` dont ${e.lots_a_decider} à décider` : ''}`);
    if (e.controle.grave) m.push('trame à contrôler');
    const n = alertes(e).reduce((t, g) => t + g.messages.length, 0);
    if (n) m.push(`${n} alerte${n > 1 ? 's' : ''}`);
    return m.join(', ');
  }

  /** Alertes des deux fichiers, sans doublon, regroupées par ligne du BL (générales d'abord). */
  export function alertes(e: EtatExportPhenix) {
    const groupes = new Map<number, { rang: number | null; article: string | null; messages: string[] }>();
    for (const a of [...e.matrice.alertes, ...e.trame.alertes]) {
      const k = a.rang ?? -1;
      const g = groupes.get(k) ?? { rang: a.rang, article: a.article, messages: [] };
      if (!g.messages.includes(a.message)) g.messages.push(a.message);
      groupes.set(k, g);
    }
    return [...groupes.entries()].sort(([a], [b]) => a - b).map(([, g]) => g);
  }
</script>

<script lang="ts">
  // Bloc « Export Phénix » d'une fiche BL, ou d'une facture (fournisseur sans BL) : recherche des articles au magasin,
  // alertes, et les deux fichiers : matrice d'intégration (commande) et trame BO Phénix
  // (fiches produits). Endpoints /api/documents/{id}/export-phenix.
  import { onDestroy } from 'svelte';
  import { api, message, sonder, telecharger } from '#lib/api.ts';
  import Bandeau from './Bandeau.svelte';
  import Confirmation from './Confirmation.svelte';
  import DocControleTrame from './DocControleTrame.svelte';
  import { jourHeure } from './DocOutils.ts';
  import Etiquette from './Etiquette.svelte';
  import Icone from './Icone.svelte';

  let {
    id,
    piece = 'bl',
    etat = $bindable(null),
    recharge = 0,
    onerreur
  }: {
    id: number;
    piece?: 'bl' | 'facture';
    etat?: EtatExportPhenix | null;
    /** Augmente quand une décision du bloc Lots change l'état (lots à décider, trame prête). */
    recharge?: number;
    onerreur: (m: string) => void;
  } = $props();

  let nouveaux = $derived(etat ? etat.lignes - etat.trouves : 0);

  let demande = $state(false);
  let arret: (() => void) | null = null;

  async function charger() {
    etat = await api.get<EtatExportPhenix>(`/api/documents/${id}/export-phenix`);
    return etat.en_cours || etat.controle.claude.etat === 'en_attente' || etat.controle.claude.etat === 'en_cours';
  }

  function suivre() {
    arret?.();
    arret = sonder(charger, 2500);
  }

  $effect(() => {
    void id;
    void recharge;
    charger()
      .then((enCours) => enCours && suivre())
      .catch((e) => onerreur(message(e)));
  });
  onDestroy(() => arret?.());

  /** La trame a un écart grave avec la pièce : son téléchargement attend une confirmation. */
  let confirmer = $state(false);
  $effect(() => {
    void id;
    confirmer = false;
  });

  /** Fichier demandé par l'API : un refus (serveur du magasin absent…) s'affiche, il n'est pas
   *  enregistré comme fichier. */
  function enregistrer(e: MouseEvent, cle: string, nom: string, confirme = false) {
    e.preventDefault();
    if (cle === 'trame' && etat?.controle.grave && !confirme) {
      confirmer = true;
      return;
    }
    confirmer = false;
    // BL sans aucun prix : la trame se télécharge après confirmation (déjà donnée si l'écart grave
    // vient d'être confirmé).
    if (cle === 'trame' && etat?.prix_absents && !confirme) {
      confirmerSansPrix = true;
      return;
    }
    envoyer(cle, nom, confirme);
  }

  let confirmerSansPrix = $state(false);

  function envoyer(cle: string, nom: string, confirme = false) {
    telecharger(`/api/documents/${id}/export-phenix/${cle}${confirme ? '?confirme=true' : ''}`, `${nom}.xlsx`).catch((x) => onerreur(`${nom} : ${message(x)}`));
  }

  async function reverifier() {
    demande = true;
    try {
      await api.post(`/api/documents/${id}/export-phenix/controle`);
      await charger();
      suivre();
    } catch (e) {
      onerreur(message(e));
    } finally {
      demande = false;
    }
  }

  async function verifier() {
    demande = true;
    try {
      await api.post(`/api/documents/${id}/export-phenix/verifier`);
      await charger();
      suivre();
    } catch (e) {
      onerreur(message(e));
    } finally {
      demande = false;
    }
  }

  let liste = $derived(etat ? alertes(etat) : []);
  /** Facture à plusieurs BL : la trame réunit les lignes de tous ses BL en un seul fichier. */
  let commune = $derived(etat?.trame_commune ?? null);
  /** Les deux fichiers : une ligne chacun ; la matrice dit son nombre de lignes s'il diffère de celui du BL, la trame le sien (articles à créer). */
  let fichiers = $derived.by(() => {
    if (!etat) return [];
    const e = etat;
    const lignes = (r: number) => `${r} ligne${r > 1 ? 's' : ''}`;
    const n = (r: number) => (r !== e.lignes ? `, ${lignes(r)}` : '');
    const creer = e.trame.rangees ? `articles à créer, ${lignes(e.trame.rangees)}` : 'rien à créer';
    const trame = e.lots_a_decider
      ? `${e.lots_a_decider} lot${e.lots_a_decider > 1 ? 's' : ''} à décider d’abord`
      : e.trame_commune?.facture_reunie
        ? `${creer} · ${e.trame_commune.bl.length > 1 ? `${e.trame_commune.bl.length} BL` : 'BL'} et facture réunis`
        : e.trame_commune
          ? `${creer} pour les ${e.trame_commune.bl.length} BL de la facture`
          : creer;
    return [
      { cle: 'matrice', nom: 'Matrice d’intégration', detail: `la commande${n(e.matrice.rangees)} · fournisseur choisi dans Phénix`, pret: e.pret },
      { cle: 'trame', nom: 'Trame BO Phénix', detail: `${trame}${e.code_fournisseur ? ` · fournisseur ${e.code_fournisseur}` : ''}`, pret: e.trame_prete && e.trame.rangees > 0 }
    ];
  });
  /** BL de la trame commune pas encore prêts (non lus, ou pas encore cherchés au magasin). */
  let attente = $derived(commune ? commune.bl.filter((b) => !b.pret) : []);
</script>

{#if etat}
  <Confirmation
    bind:ouvert={confirmerSansPrix}
    titre="Télécharger la trame sans prix ?"
    libelle="Télécharger quand même"
    onconfirmer={() => envoyer('trame', 'Trame BO Phénix')}
  >
    <p>Ce BL n’imprime aucun prix : la trame aura des prix d’achat vides et des quantités en cartons, pas en unités. Mieux vaut attendre la facture, qui la complétera.</p>
  </Confirmation>
  <div class="export">
    {#if etat.en_cours}
      <Bandeau ton="info" role="status">Recherche des articles au magasin en cours…</Bandeau>
    {:else if etat.erreur}
      <Bandeau ton="erreur" titre="Recherche au magasin impossible.">
        {etat.erreur}
        {#snippet action()}<button type="button" class="btn sm" onclick={verifier} disabled={demande}>Relancer</button>{/snippet}
      </Bandeau>
    {:else if etat.serveur && !etat.verifie_le}
      <Bandeau ton="attention" titre="Articles pas encore cherchés au magasin.">
        La matrice et la trame reprennent toutes les lignes ; la recherche sert aux lots et aux codes du magasin.
        {#snippet action()}<button type="button" class="btn sm" onclick={verifier} disabled={demande}>Chercher au magasin</button>{/snippet}
      </Bandeau>
    {/if}
    {#if etat.a_relire}
      <Bandeau ton="attention">{piece === 'bl' ? 'BL lu' : 'Facture lue'} avant l’export : ni gencod ni colisage. « Relire en détail » pour les lire, s’ils sont imprimés.</Bandeau>
    {/if}

    {#if etat.prix_absents}
      <Bandeau ton="attention" titre="Prix absents du BL.">
        La trame sera complète quand la facture arrivera : sans elle, ni prix d’achat ni quantités en unités (un carton de 12 compte 1).
      </Bandeau>
    {/if}

    <div class="fichiers">
      {#each fichiers as f (f.cle)}
        {#if f.pret}
          <a class="fichier" href="/api/documents/{id}/export-phenix/{f.cle}" download onclick={(e) => enregistrer(e, f.cle, f.nom)}>
            <Icone nom="fichier" /><span class="txt"><span class="nom">{f.nom}</span><span class="det">{f.detail}</span></span><Icone nom="telecharger" class="dl" />
          </a>
        {:else}
          <span class="fichier desactive" aria-disabled="true">
            <Icone nom="fichier" /><span class="txt"><span class="nom">{f.nom}</span><span class="det">{f.detail}</span></span><Icone nom="telecharger" class="dl" />
          </span>
        {/if}
      {/each}
    </div>
    {#if confirmer && etat}
      <Bandeau ton="erreur" titre="Cette trame ne correspond pas à la pièce." role="alert">
        Le contrôle a trouvé un écart grave (voir ci-dessous) : la trame risque d’importer de faux prix ou de fausses quantités dans Phénix.
        {#snippet action()}
          <button type="button" class="btn sm" onclick={(e) => enregistrer(e, 'trame', 'Trame BO Phénix', true)}>Télécharger quand même</button>
          <button type="button" class="btn sm" onclick={() => (confirmer = false)}>Annuler</button>
        {/snippet}
      </Bandeau>
    {/if}
    {#if etat.trame_prete && etat.trame.rangees > 0}
      <DocControleTrame controle={etat.controle} {demande} onverifier={reverifier} />
    {/if}
    {#if commune}
      <p class="commune">
        {#if commune.facture_reunie}
          Une seule trame réunit la facture{commune.facture_numero ? ` ${commune.facture_numero}` : ''} et
          {commune.bl.length > 1 ? 'ses BL' : 'son BL'} :
        {:else}
          Une seule trame pour la facture{commune.facture_numero ? ` ${commune.facture_numero}` : ''} :
        {/if}
        {#each commune.bl as b, i (b.id)}{i ? ', ' : ''}{#if b.id === id}<b>{b.numero ?? 'ce BL'}</b>{:else}<a href="/documents/{b.id}">{b.numero ?? 'BL sans n°'}</a>{/if}{/each}.
        {#if commune.facture_reunie}
          Gencod, colisage et désignation du BL ; prix et quantités de la facture.
        {/if}
        {#if attente.length}
          En attente de {attente.map((b) => b.numero ?? 'BL sans n°').join(', ')} (lecture ou recherche au magasin).
        {/if}
      </p>
    {/if}
    {#if etat.verifie_le && !etat.erreur}
      <p class="etat-magasin" title="Chaque ligne est cherchée au magasin. La trame reprend toutes les lignes, connues ou non.">
        <Etiquette ton={etat.lots_a_decider ? 'alerte' : 'ok'}>{etat.trouves} connu{etat.trouves > 1 ? 's' : ''} du magasin</Etiquette>
        <span>{nouveaux} nouveau{nouveaux > 1 ? 'x' : ''}{etat.lots ? `, ${etat.lots} lot${etat.lots > 1 ? 's' : ''}${etat.lots_a_decider ? ` dont ${etat.lots_a_decider} à décider` : ''}` : ''} · {jourHeure(etat.verifie_le)}</span>
        <button type="button" class="btn-lien" onclick={verifier} disabled={demande || etat.en_cours}>Rechercher</button>
      </p>
    {/if}
    {#if liste.length}
      <ul class="alertes">
        {#each liste as g (g.rang ?? -1)}
          <li>
            {#if g.rang !== null}<span class="quelle">Ligne {g.rang + 1}{g.article ? `, ${g.article}` : ''}</span>{' : '}{/if}{g.messages.join(' ; ')}.
          </li>
        {/each}
      </ul>
    {/if}
  </div>
{/if}

<style>
  .export :global(.bandeau) {
    margin-bottom: var(--e2);
  }
  .fichiers {
    display: grid;
    gap: var(--e2);
  }
  .commune {
    margin: var(--e2) 0 0;
    font-size: 14px;
    color: var(--text2);
  }
  .fichier {
    display: flex;
    align-items: center;
    gap: 10px;
    border: 1px solid var(--line);
    border-radius: var(--r2);
    padding: var(--e2) 10px;
    color: var(--text);
    text-decoration: none;
  }
  a.fichier:hover {
    background: var(--bg);
  }
  .fichier > :global(svg.i:first-child) {
    color: var(--text2);
  }
  .fichier :global(.dl) {
    margin-left: auto;
    color: var(--accent);
  }
  .fichier.desactive {
    background: var(--desact-bg);
    color: var(--desact);
  }
  .fichier.desactive :global(.dl) {
    color: var(--desact);
  }
  .txt {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .nom {
    font-weight: 600;
  }
  .det {
    font-size: 14px;
    color: var(--muted);
  }
  .etat-magasin {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px var(--e2);
    margin: var(--e3) 0 0;
    font-size: 14px;
    color: var(--text2);
  }
  .etat-magasin .btn-lien {
    margin-left: auto;
  }
  .alertes {
    margin: var(--e3) 0 0;
    padding-left: 18px;
    font-size: 15px;
    color: var(--text2);
  }
  .alertes li {
    margin-bottom: 2px;
  }
  .quelle {
    color: var(--text);
    font-weight: 500;
  }
</style>
