<script lang="ts" module>
  import type { ColonneTri } from '#lib/tri.ts';
  export type FiltreDocuments = { v: string; l: string; params: Record<string, string> };
  /** Colonnes triables des listes de documents (liste blanche du serveur : `TRI_DOCUMENTS`). */
  export const TRI_DOCUMENTS: ColonneTri[] = [
    { cle: 'recu', libelle: 'Reçu', croissant: false, genre: 'date' },
    { cle: 'date', libelle: 'Date', croissant: false, genre: 'date' },
    { cle: 'echeance', libelle: 'Échéance', croissant: true, genre: 'date' },
    { cle: 'fournisseur', libelle: 'Fournisseur', croissant: true, genre: 'texte' },
    { cle: 'numero', libelle: 'N°', croissant: true, genre: 'texte' },
    { cle: 'montant', libelle: 'Montant', croissant: false, genre: 'nombre' }
  ];
</script>

<script lang="ts">
  // Onglets Factures, Avoirs, BL, Envois : les documents reçus, les plus récents en haut, groupés par
  // jour de réception (paramètres de GET /api/documents).
  // Ordinateur (≥ 1024 px), rien d'ouvert : tableau pleine largeur, en-têtes de colonnes = tri, filtres
  // en sélecteur segmenté à côté du titre. Pièce ouverte (?doc=ID) : liste étroite en tuiles | fiche | aperçu
  // (la liste se replie sous 1600 px, Volets). Tablette et téléphone : la liste en tuiles, filtres en barre segmentée.
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { untrack } from 'svelte';
  import { requete, sonder } from '#lib/api.ts';
  import { annulations } from '#lib/annulations.svelte.ts';
  import { deplacer, fleche, montrer, raccourcis, type Gestionnaire } from '#lib/clavier.ts';
  import { rafraichirCompteurs } from '#lib/compteurs.svelte.ts';
  import { libelleEtat, libelleStatutEnvoi, nomCourtSociete, tonEtat, tonStatutEnvoi, type Ton } from '#lib/libelles.ts';
  import { filtreGarde, garderFiltre } from '#lib/filtres.ts';
  import { Liste, parJour } from '#lib/liste.svelte.ts';
  import { lireTri, parametresTri } from '#lib/tri.ts';
  import EnTetesTableau, { type ColonneTableau } from './EnTetesTableau.svelte';
  import EnTetesTri from './EnTetesTri.svelte';
  import ErreurAction from './ErreurAction.svelte';
  import { societe } from '#lib/societe.svelte.ts';
  import type { LigneDocument } from '#lib/types.ts';
  import Chargement from './Chargement.svelte';
  import DocFiche, { type ResultatFiche } from './DocFiche.svelte';
  import { blSansFacture, dateFr, nomCourtDocument, typeNumero } from './DocOutils.ts';
  import { formatMontant } from './Montant.svelte';
  import Etiquette from './Etiquette.svelte';
  import Icone from './Icone.svelte';
  import Kbd from './Kbd.svelte';
  import Montant from './Montant.svelte';
  import Vide from './Vide.svelte';
  import Volets from './Volets.svelte';
  import SelectionLot from './SelectionLot.svelte';
  import { bulleNotes } from './NotesOutils.ts';
  import { Selection } from '#lib/selection.svelte.ts';

  let {
    titre,
    chemin,
    filtres,
    rechercheType,
    videTitre,
    singulier,
    section,
    sansSuite,
    pied = 'chercher',
    filtreLot,
    colonnesTri = TRI_DOCUMENTS
  }: {
    /** « Factures », « BL ». */
    titre: string;
    /** `/factures`, `/bl`. */
    chemin: string;
    /** Le premier est le filtre par défaut. */
    filtres: FiltreDocuments[];
    rechercheType: string;
    videTitre: string;
    /** « une facture », « un BL ». */
    singulier: string;
    /** Position dans la barre de l'aperçu : « Facture 1 sur 12 ». */
    section: string;
    /** Pied de la fiche quand rien ne suit : « Aucune autre facture dans cette liste ». */
    sansSuite: string;
    /** Rappel de touche du pied de liste, après J K. */
    pied?: 'chercher' | 'valider';
    /** Filtre où les pièces sans alerte se cochent pour « Valider N pièces » (Factures, Avoirs). */
    filtreLot?: string;
    /** Colonnes triables (sans l'échéance pour les BL). */
    colonnesTri?: ColonneTri[];
  } = $props();

  let docId = $derived(Number(page.url.searchParams.get('doc')) || null);
  // Le dernier filtre choisi est gardé (par navigateur) et revient à l'ouverture de la liste.
  // Un lien vers un document précis (?doc=) ne l'applique pas : le document peut être hors de ce filtre.
  let memoire = $state<string | null>(untrack(() => filtreGarde(chemin)));
  let filtreUrl = $derived(page.url.searchParams.get('filtre'));
  $effect(() => {
    if (filtreUrl && filtres.some((f) => f.v === filtreUrl) && filtreUrl !== memoire) {
      memoire = filtreUrl;
      garderFiltre(chemin, filtreUrl === filtres[0].v ? null : filtreUrl);
    }
  });
  let memoireValide = $derived(memoire && filtres.some((f) => f.v === memoire) ? memoire : null);
  let filtreV = $derived(filtreUrl ?? (docId ? null : memoireValide) ?? filtres[0].v);
  let filtre = $derived(filtres.find((f) => f.v === filtreV) ?? filtres[0]);

  // Tri choisi par les en-têtes (?tri=&sens=), fait par le serveur ; la pagination suit.
  let tri = $derived(lireTri(page.url.searchParams, colonnesTri));
  let paramsTri = $derived(parametresTri(tri));
  let triCle = $derived(JSON.stringify(paramsTri));
  const lst = new Liste<LigneDocument>((p) => `/api/documents${requete({ societe: societe.id, ...filtre.params, ...paramsTri, page: p })}`);

  $effect(() => {
    void societe.id;
    void filtre;
    void triCle;
    untrack(() => void lst.lire());
    return sonder(async () => {
      if (document.visibilityState !== 'visible') return;
      // Ne pas faire bouger les lignes sous la souris ou le focus : on relira au prochain passage.
      if (listeEl && (listeEl.matches(':hover') || listeEl.contains(document.activeElement))) return;
      const avant = lst.total;
      await lst.lire(true);
      if (lst.total !== avant) majListe = `Liste mise à jour : ${lst.total} ${lst.total > 1 ? 'éléments' : 'élément'}`;
    }, 60_000);
  });
  // Validation annulée depuis le message du bas : la pièce revient dans la liste.
  $effect(() => annulations.surAnnulation(() => void lst.lire(true)));
  /** Annonce aux lecteurs d'écran, quand la liste change toute seule. */
  let majListe = $state('');

  // Groupes par jour de réception quand la liste est triée par réception ; sinon une seule suite.
  let parReception = $derived(tri.cle === 'recu');
  let groupes = $derived(parReception ? parJour(lst.elements, (d) => d.date_mail) : [{ titre: '', elements: lst.elements }]);

  // Validation par lot : cases à cocher dans le filtre « À contrôler » (Factures, Avoirs).
  let lotActif = $derived(!!filtreLot && filtreV === filtreLot);
  const sel = new Selection();
  let idsListe = $derived(lst.elements.map((d) => d.id));
  $effect(() => {
    if (!lotActif) {
      untrack(() => sel.rien());
      return;
    }
    const ids = idsListe;
    untrack(() => void sel.actualiser(ids));
  });

  function lien(id: number | null, f = filtreV) {
    // Le filtre d'origine reste implicite, sauf si un autre est gardé : il faut alors le nommer pour le retrouver.
    const implicite = f === filtres[0].v && !(memoireValide && memoireValide !== filtres[0].v);
    return `${chemin}${requete({ filtre: implicite ? '' : f, doc: id, ...(f === filtreV ? parametresTri(tri) : {}) })}`;
  }

  /** Où en est le document, en deux mots. */
  function statut(d: LigneDocument): { texte: string; ton: Ton } | null {
    if (d.etat !== 'lu') return { texte: libelleEtat(d.etat), ton: tonEtat(d.etat) };
    if (d.type === 'bl') return d.verifie ? { texte: 'Validé', ton: 'ok' } : { texte: 'À contrôler', ton: 'alerte' };
    const e = d.type === 'avoir' ? '' : 'e';
    if (d.statut_depot === 'depose') return { texte: `Envoyé${e}`, ton: 'ok' };
    // Prête à partir mais pas encore validée par un humain : encore à contrôler.
    if (d.statut_depot === 'pret' && !d.verifie) return { texte: 'À contrôler', ton: 'alerte' };
    if (d.statut_depot === 'pret' && !e) return { texte: 'Validé', ton: tonStatutEnvoi('pret') };
    if (d.statut_depot) return { texte: libelleStatutEnvoi(d.statut_depot), ton: tonStatutEnvoi(d.statut_depot) };
    return d.verifie ? { texte: `Validé${e}`, ton: 'ok' } : { texte: 'À contrôler', ton: 'alerte' };
  }

  /** Étiquettes d'une ligne, la plus utile d'abord : l'état, puis ce qui demande un regard. */
  const MAX_ETIQUETTES = 2;
  function etiquettesDe(d: LigneDocument, s: { texte: string; ton: Ton } | null) {
    const l: { texte: string; ton: Ton; title?: string; lf?: boolean }[] = [];
    if (s && !repeteFiltre(s.texte)) l.push({ texte: s.texte, ton: s.ton });
    if (d.articles_ecart)
      l.push({
        texte: `${d.articles_ecart} écart${d.articles_ecart > 1 ? 's' : ''} BL`,
        ton: 'alerte',
        title: 'Articles manquants, en trop ou à un autre prix entre facture et BL'
      });
    // Le tableau a sa colonne Logiflow : l'étiquette n'y sert qu'au nom lu de la ligne.
    if (d.type === 'facture' && d.logiflow_trouves !== null && d.logiflow_attendus > 0 && d.logiflow_trouves < d.logiflow_attendus)
      l.push({ texte: `Logiflow ${d.logiflow_trouves}/${d.logiflow_attendus}`, ton: 'alerte', title: 'Retrouvés dans Logiflow : BL liés, BL cités, sinon n° de commande', lf: true });
    if (blAttente.has(d.id)) l.push({ texte: 'En attente de facture', ton: 'info' });
    if (d.remise_ht && d.remise_ht > 0.005)
      l.push({ texte: `Remise ${formatMontant(d.remise_ht)}`, ton: 'info', title: 'Remise déduite sur la facture : le total ne correspond pas aux BL' });
    return l;
  }

  /** Nom lu par les lecteurs d'écran : tout ce que la ligne montre, en une phrase. */
  function nomLigne(d: LigneDocument, e: { texte: string }[]): string {
    const p = [
      d.fournisseur ?? d.fournisseur_nom ?? 'Fournisseur non reconnu',
      typeNumero(d.type, d.numero) + (d.societe ? `, ${nomCourtSociete(d.societe)}` : ''),
      d.montant_ttc !== null ? formatMontant(d.montant_ttc) : '',
      ...e.map((x) => x.texte)
    ];
    if (d.notes) p.push(bulleNotes(d.notes, d.derniere_note));
    return p.filter(Boolean).join(', ');
  }

  let annonce = $state('');
  let annoncePour = 0;
  $effect(() => {
    if (docId !== annoncePour) annonce = '';
  });
  /** Validé ou écarté : la liste est relue et le document suivant de la liste s'ouvre. */
  async function apres(r: ResultatFiche) {
    const i = lst.elements.findIndex((d) => d.id === r.id);
    const suivant = lst.elements[i + 1]?.id ?? null;
    void rafraichirCompteurs();
    await lst.lire(true);
    annonce = r.info;
    annoncePour = suivant ?? 0;
    await goto(lien(suivant), { replace: true });
  }

  const heure = new Intl.DateTimeFormat('fr-FR', { timeZone: 'Europe/Paris', hour: '2-digit', minute: '2-digit' });
  const heureDe = (iso: string | null) => (iso ? heure.format(new Date(iso)) : '');
  const jourHeure = new Intl.DateTimeFormat('fr-FR', { timeZone: 'Europe/Paris', day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' });
  /** Réception : l'heure sous un intertitre de jour, sinon « 26/11 10:12 ». */
  const recuDe = (iso: string | null) => (!iso ? '' : parReception ? heureDe(iso) : jourHeure.format(new Date(iso)).replace(',', ''));

  // ---------- Tableau (ordinateur, rien d'ouvert) ----------
  let large = $state(true);
  $effect(() => {
    const mq = window.matchMedia('(min-width: 1024px)');
    large = mq.matches;
    const suivre = (e: MediaQueryListEvent) => (large = e.matches);
    mq.addEventListener('change', suivre);
    return () => mq.removeEventListener('change', suivre);
  });
  let enTableau = $derived(large && !docId);
  let avecEcheance = $derived(colonnesTri.some((c) => c.cle === 'echeance'));
  /** Factures, Logiflow réglé : BL liés reconnus dans Logiflow (« 1/2 »). */
  let avecLogiflow = $derived(section === 'Facture' && (lst.elements ?? []).some((d) => d.logiflow_trouves !== null));
  /** Factures d'achat : le montant HT (le CA d'achat) à côté du TTC. */
  let avecHt = $derived(section === 'Facture');
  let colonnes = $derived<ColonneTableau[]>([
    { libelle: 'Fournisseur', tri: 'fournisseur' },
    { libelle: 'N°', tri: 'numero' },
    { libelle: 'Société' },
    { libelle: section === 'Facture' ? 'Reçue' : 'Reçu', tri: 'recu' },
    { libelle: 'Date', tri: 'date' },
    ...(avecEcheance ? [{ libelle: 'Échéance', tri: 'echeance' }] : []),
    ...(avecLogiflow ? [{ libelle: 'Logiflow' }] : []),
    { libelle: 'État' },
    ...(avecHt ? [{ libelle: 'Montant HT', droite: true }] : []),
    { libelle: 'Montant TTC', tri: 'montant', droite: true }
  ]);
  let gabarit = $derived(
    [
      lotActif ? '44px' : '',
      'minmax(170px, 2fr) minmax(110px, 1.3fr) minmax(80px, 0.8fr) 104px 96px',
      avecEcheance ? '96px' : '',
      avecLogiflow ? '84px' : '',
      'minmax(150px, 1.6fr)',
      avecHt ? 'minmax(110px, 0.8fr)' : '',
      'minmax(120px, 0.9fr)'
    ]
      .filter(Boolean)
      .join(' ')
  );
  /** « Envoyée » sous le filtre « Envoyées » : même mot, sans le pluriel ni le féminin. */
  const racine = (t: string) => t.toLowerCase().replace(/s$/, '').replace(/e$/, '');
  /** L'étiquette d'état répète-t-elle le filtre actif (« À contrôler » sous « À contrôler ») ? Alors on la tait. */
  const repeteFiltre = (texte: string) => racine(texte) === racine(filtre.l);

  // BL sans facture liée : étiquette « En attente de facture ».
  let blAttente = $state(new Set<number>());
  $effect(() => {
    const ids = lst.elements.filter((d) => d.type === 'bl' && d.etat === 'lu').map((d) => d.id);
    if (!ids.length) {
      blAttente = new Set();
      return;
    }
    void blSansFacture(ids).then((r) => (blAttente = r));
  });

  let listeEl = $state<HTMLElement>();
  let indice = $derived(lst.elements.findIndex((d) => d.id === docId));
  let position = $derived(indice >= 0 ? { section, n: indice + 1, total: lst.total } : null);
  let ensuite = $derived.by(() => {
    const s = indice >= 0 ? lst.elements[indice + 1] : undefined;
    return s ? nomCourtDocument({ fournisseur: s.fournisseur ?? s.fournisseur_nom, type: s.type, numero: s.numero }) : undefined;
  });
  function deplacerDe(sens: 1 | -1) {
    const i = deplacer(indice, sens, lst.elements.length);
    if (i < 0) return;
    const id = lst.elements[i].id;
    void goto(lien(id), { replace: true }).then(() => montrer(listeEl, `[data-id="${id}"]`));
  }
  $effect(() => {
    const carte: Record<string, Gestionnaire> = {
      j: () => deplacerDe(1),
      k: () => deplacerDe(-1),
      ArrowDown: fleche(() => deplacerDe(1)),
      ArrowUp: fleche(() => deplacerDe(-1))
    };
    // Espace coche ou décoche la pièce ouverte (sur une case ou un bouton : comportement normal).
    if (lotActif)
      carte[' '] = (e) => {
        const t = e.target as HTMLElement | null;
        if (!docId || t?.closest('input, button, select, textarea, dialog')) return false;
        if (!sel.possible(docId) && !sel.coches.has(docId)) return false;
        sel.basculer(docId);
      };
    if (docId) carte.Escape = () => void goto(lien(null));
    else
      carte.Enter = () => {
        if (!lst.elements[0]) return false;
        void goto(lien(lst.elements[0].id));
      };
    return raccourcis(carte, { dansLesChamps: [] });
  });
</script>

<svelte:head><title>{titre} · GMFlow</title></svelte:head>

<Volets ouvert={!!docId} tableau={large} libelleListe={titre}>
  {#snippet liste()}
    <div class="liste-h" class:tete-tableau={enTableau}>
      <h1>{titre} <span class="num">{lst.total}</span></h1>
      {#if enTableau}
        <div class="seg" role="group" aria-label="Filtre">
          {#each filtres as f (f.v)}
            <a href={lien(null, f.v)} aria-current={filtreV === f.v ? 'true' : undefined} data-sveltekit-replacestate>{f.l}</a>
          {/each}
        </div>
      {/if}
      <span class="sp"></span>
      {#if enTableau || !large}
        <a class="btn-icone" href="/recherche?type={rechercheType}" aria-label="Chercher dans {titre.toLowerCase()}" title="Chercher dans {titre.toLowerCase()}"><Icone nom="chercher" /></a>
      {/if}
    </div>
    {#if large && !enTableau}
      <!-- pièce ouverte : le filtre en liste déroulante sous le titre (le changer ferme la pièce) -->
      <label class="filtre-court">
        <span class="sr-seul">Filtre</span>
        <select value={filtreV} onchange={(e) => void goto(lien(null, e.currentTarget.value), { replaceState: true })}>
          {#each filtres as f (f.v)}<option value={f.v}>{f.l}</option>{/each}
        </select>
      </label>
    {/if}
    {#if !large}
      <div class="seg seg-liste" role="group" aria-label="Filtre">
        {#each filtres as f (f.v)}
          <a href={lien(null, f.v)} aria-current={filtreV === f.v ? 'true' : undefined} data-sveltekit-replacestate>{f.l}</a>
        {/each}
      </div>
      <EnTetesTri colonnes={colonnesTri} {tri} retirer={['doc']} />
    {/if}
    <div class="sr-seul" role="status" aria-live="polite">{majListe}</div>
    <div class="liste-s" class:t-defile={enTableau} bind:this={listeEl}>
      {#if lotActif && lst.charge}<SelectionLot {sel} ids={idsListe} partie="tete" />{/if}
      {#if lst.erreur}
        <ErreurAction erreur={lst.erreurBrute} titre="Liste non chargée." onreessayer={() => lst.lire()} />
      {/if}
      {#if !lst.charge}
        <Chargement texte="Chargement" />
      {:else if !lst.elements.length}
        <Vide compact icone="fichier" titre={videTitre} texte="Rien avec ce filtre pour l’instant." />
      {:else if enTableau}
        <!-- Tableau : une rangée = un lien vers la pièce ; les en-têtes trient (le serveur trie, la pagination suit). -->
        <div class="tableau" style:--gabarit={gabarit}>
          <EnTetesTableau {colonnes} {colonnesTri} {tri} retirer={['doc']} caseLot={lotActif} />
          {#each groupes as g (g.titre)}
            {#if g.titre}<div class="t-jour">{g.titre} <span class="num">{g.elements.length}</span></div>{/if}
            {#each g.elements as d (d.id)}
              {@const etiquettes = etiquettesDe(d, statut(d))}
              {@const vues = avecLogiflow ? etiquettes.filter((e) => !e.lf) : etiquettes}
              {@const raison = lotActif ? sel.raison(d.id) : ''}
              <div class="t-ligne">
                {#if lotActif}
                  <div class="t-case">
                    <input
                      type="checkbox"
                      aria-label="Choisir : {nomLigne(d, etiquettes)}"
                      aria-describedby={raison ? `lot-r-${d.id}` : undefined}
                      title={raison || undefined}
                      disabled={!sel.possible(d.id)}
                      checked={sel.coches.has(d.id)}
                      onchange={() => sel.basculer(d.id)}
                    />
                  </div>
                {/if}
                <a class="t-lien" aria-label={nomLigne(d, etiquettes)} href={lien(d.id)} data-id={d.id}>
                  <span class="t-f">{d.fournisseur ?? d.fournisseur_nom ?? 'Fournisseur non reconnu'}</span>
                  <span class="num">{d.numero ?? '—'}</span>
                  <span>{d.societe ? nomCourtSociete(d.societe) : ''}</span>
                  <span class="num">{recuDe(d.date_mail)}</span>
                  <span class="num">{dateFr(d.date_document, true)}</span>
                  {#if avecEcheance}<span class="num">{d.date_echeance ? dateFr(d.date_echeance, true) : ''}</span>{/if}
                  {#if avecLogiflow}
                    <span class="t-lf">
                      {#if d.logiflow_trouves !== null && d.logiflow_attendus > 0}
                        <Etiquette ton={d.logiflow_trouves >= d.logiflow_attendus ? 'ok' : 'alerte'} title="Retrouvés dans Logiflow : BL liés, BL cités, sinon n° de commande">{d.logiflow_trouves}/{d.logiflow_attendus}</Etiquette>
                      {:else}<span class="t2" title="Aucun BL lié">—</span>{/if}
                    </span>
                  {/if}
                  <span class="t-etat">
                    {#each vues.slice(0, MAX_ETIQUETTES) as e (e.texte)}<Etiquette ton={e.ton} title={e.title}>{e.texte}</Etiquette>{/each}
                    {#if vues.length > MAX_ETIQUETTES}
                      {@const reste = vues.slice(MAX_ETIQUETTES)}
                      <Etiquette ton="pale" title={reste.map((e) => e.texte).join(', ')}>+{reste.length}</Etiquette>
                    {/if}
                    {#if d.notes}<span class="pastille-note" title={bulleNotes(d.notes, d.derniere_note)}><Icone nom="crayon" />{d.notes > 1 ? `${d.notes} notes` : 'Note'}</span>{/if}
                  </span>
                  {#if avecHt}<span class="t-m">{#if d.montant_ht !== null}<Montant valeur={d.montant_ht} avoir={d.type === 'avoir'} />{:else}—{/if}</span>{/if}
                  <span class="t-m">{#if d.montant_ttc !== null}<Montant valeur={d.montant_ttc} avoir={d.type === 'avoir'} />{:else}—{/if}</span>
                </a>
                {#if raison}<div class="raison-lot t-raison" id="lot-r-{d.id}">{raison}</div>{/if}
              </div>
            {/each}
          {/each}
        </div>
        {#if lotActif}<SelectionLot {sel} ids={idsListe} partie="barre" onvalide={() => void lst.lire(true)} />{/if}
      {:else}
        {#each groupes as g (g.titre)}
          {#if g.titre}<div class="jour-h">{g.titre} <span class="num">{g.elements.length}</span></div>{/if}
          {#each g.elements as d (d.id)}
            {@const s = statut(d)}
            {@const blSansMontant = d.type === 'bl' && d.montant_ttc === null}
            {@const etiquettes = etiquettesDe(d, s)}
            {@const raison = lotActif ? sel.raison(d.id) : ''}
            <div class={lotActif ? 'ligne-lot' : 'sans-lot'} class:cur={lotActif && docId === d.id}>
            {#if lotActif}
              <div class="case-lot">
                <input
                  type="checkbox"
                  aria-label="Choisir : {nomLigne(d, etiquettes)}"
                  aria-describedby={raison ? `lot-r-${d.id}` : undefined}
                  title={raison || undefined}
                  disabled={!sel.possible(d.id)}
                  checked={sel.coches.has(d.id)}
                  onchange={() => sel.basculer(d.id)}
                />
              </div>
            {/if}
            <a class="ligne" class:avec-case={lotActif} aria-label={nomLigne(d, etiquettes)} class:cur={docId === d.id} aria-current={docId === d.id ? 'true' : undefined} href={lien(d.id)} data-id={d.id}>
              <div class="a">{d.fournisseur ?? d.fournisseur_nom ?? 'Fournisseur non reconnu'}</div>
              {#if blSansMontant}
                <div class="r doc-heure">{parReception ? heureDe(d.date_mail) : dateFr(d.date_document, true)}</div>
              {:else}
                <div class="r">{#if d.montant_ttc !== null}<Montant valeur={d.montant_ttc} avoir={d.type === 'avoir'} />{/if}</div>
              {/if}
              <div class="b">
                <span class="num-d">{typeNumero(d.type, d.numero)}{d.societe ? ',' : ''}</span>
                {#if d.societe}<span class="txt">{nomCourtSociete(d.societe)}</span>{/if}
              </div>
              {#if !blSansMontant}
                <div class="r2">{parReception ? heureDe(d.date_mail) : tri.cle === 'echeance' && d.date_echeance ? `Échéance ${dateFr(d.date_echeance, true)}` : dateFr(d.date_document, true)}</div>
              {/if}
              {#if etiquettes.length || d.notes}
                <div class="c">
                  {#each etiquettes.slice(0, MAX_ETIQUETTES) as e (e.texte)}<Etiquette ton={e.ton} title={e.title}>{e.texte}</Etiquette>{/each}
                  {#if etiquettes.length > MAX_ETIQUETTES}
                    {@const reste = etiquettes.slice(MAX_ETIQUETTES)}
                    <Etiquette ton="pale" title={reste.map((e) => e.texte).join(', ')}>+{reste.length}</Etiquette>
                  {/if}
                  {#if d.notes}<span class="pastille-note" title={bulleNotes(d.notes, d.derniere_note)}><Icone nom="crayon" />{d.notes > 1 ? `${d.notes} notes` : 'Note'}</span>{/if}
                </div>
              {/if}
            </a>
            {#if raison}<div class="raison-lot" id="lot-r-{d.id}">{raison}</div>{/if}
            </div>
          {/each}
        {/each}
        {#if lst.reste > 0}
          <button type="button" class="plus" disabled={lst.enCours} onclick={() => lst.plus()}>
            {lst.enCours ? 'Chargement…' : `Afficher les plus anciens (${lst.reste})`}
          </button>
        {/if}
        {#if lotActif}<SelectionLot {sel} ids={idsListe} partie="barre" onvalide={() => void lst.lire(true)} />{/if}
      {/if}
    </div>
    {#if enTableau}
      <!-- Sous le tableau : le bas de la page est rempli, avec le compte ou « plus anciens ». -->
      <div class="t-fin">
        {#if lst.charge && lst.elements.length}
          {#if lst.reste > 0}
            <button type="button" class="plus" disabled={lst.enCours} onclick={() => lst.plus()}>
              {lst.enCours ? 'Chargement…' : `Afficher les plus anciens (${lst.reste})`}
            </button>
          {:else}
            <span>{lst.total} {lst.total > 1 ? 'pièces' : 'pièce'} · tout est affiché</span>
          {/if}
        {/if}
      </div>
      <div class="liste-f">
        <span><Kbd t="J" /><Kbd t="K" /> se déplacer · <Kbd t="Enter" /> ouvrir</span>
        {#if lotActif}<span><Kbd t="Espace" /> cocher</span>{/if}
        <span class="sp"></span>
        <span><Kbd t="?" /> raccourcis</span>
      </div>
    {:else}
      <div class="liste-f">
        <span><Kbd t="J" /><Kbd t="K" /> suivant, précédent</span>
        {#if lotActif}<span><Kbd t="Espace" /> cocher</span>{/if}
        <span><Kbd t="?" /> aide</span>
        {#if !large}
          {#if pied === 'valider'}<span><Kbd t="Enter" /> valider</span>{:else}<span><Kbd t="/" /> chercher</span>{/if}
        {/if}
      </div>
    {/if}
  {/snippet}

  {#snippet detail()}
    {#if docId}
      <DocFiche
        id={docId}
        retour={lien(null)}
        retourLibelle={titre}
        {position}
        {ensuite}
        {sansSuite}
        {annonce}
        onfait={apres}
        onchange={() => lst.lire(true)}
        onprecedent={indice > 0 ? () => deplacerDe(-1) : undefined}
        onsuivant={indice >= 0 && indice < lst.elements.length - 1 ? () => deplacerDe(1) : undefined}
      />
    {/if}
  {/snippet}

  {#snippet vide()}
    <Vide icone="fichier" titre="Choisissez {singulier}" texte="Cliquez sur une ligne pour voir le document, ses montants et le mail d’origine." />
  {/snippet}
</Volets>

<style>
  /* pièce ouverte : le filtre en liste déroulante, sur la ligne du titre */
  .filtre-court {
    flex: none;
    position: relative;
    padding: var(--e2) var(--e4);
    border-bottom: 1px solid var(--line);
  }
  .filtre-court select {
    width: 100%;
    height: 36px;
    font-size: 15px;
  }

  .sans-lot {
    display: contents;
  }
  /* Filtre « À contrôler » : une case à gauche de chaque ligne, la raison dessous si elle n'est pas cochable. */
  .ligne-lot {
    display: grid;
    grid-template-columns: 36px minmax(0, 1fr);
    border-radius: var(--r2);
  }
  .ligne-lot.cur {
    background: var(--sunk);
  }
  .ligne-lot .ligne {
    padding-left: 4px;
  }
  .ligne-lot .ligne.cur {
    background: none;
  }
  .case-lot {
    display: flex;
    justify-content: center;
    padding-top: 14px;
  }
  .raison-lot {
    grid-column: 2;
    padding: 0 16px 10px 4px;
    margin-top: -6px;
    color: var(--muted);
    font-size: 14px;
  }
  @media (max-width: 760px) {
    .ligne-lot {
      grid-template-columns: 44px minmax(0, 1fr);
    }
    .case-lot {
      padding-top: 0;
      align-items: flex-start;
    }
    .case-lot input {
      width: 22px;
      height: 22px;
      margin: 12px 0;
    }
  }
  .num-d {
    flex: none;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .txt {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* Pièce avec au moins une note interne (survol : début de la dernière). */
  .pastille-note {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 0 6px;
    border-radius: var(--r-etiq);
    background: var(--sunk);
    color: var(--text2);
    font-size: 14px;
    line-height: 24px;
    white-space: nowrap;
  }
  .pastille-note :global(.i) {
    width: 14px;
    height: 14px;
  }
  .doc-heure {
    font-size: 14px;
    font-weight: 400;
    color: var(--text2);
  }
</style>
