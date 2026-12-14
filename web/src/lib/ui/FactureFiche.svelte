<script lang="ts">
  // Page d'une facture émise (Facturation) : frise en haut, la facture à gauche (formulaire tant que
  // c'est un brouillon, lecture ensuite), son PDF à droite. Zone d'actions en bas de la fiche :
  // `barreActions` (#lib/facturation.ts), où les lots suivants ajoutent Envoyer, payer, etc.
  // `id` nul = nouvelle facture (formulaire vide, PDF après enregistrement).
  import { untrack } from 'svelte';
  import { api, message } from '#lib/api.ts';
  import { barreActions, etapesFacture, libelleNature, libelleStatut, nomFacture, nombre, prochainNumero, tonStatut, totaux } from '#lib/facturation.ts';
  import { dateFr } from './DocOutils.ts';
  import type { CategorieOperation, ClientFacture, EntreeFacture, FicheFactureEmise, SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from './Bandeau.svelte';
  import BarreAction from './BarreAction.svelte';
  import EmettreEnvoyer from './EmettreEnvoyer.svelte';
  import FactureEnvoi from './FactureEnvoi.svelte';
  import { societe as societeChoisie } from '#lib/societe.svelte.ts';
  import Champ from './Champ.svelte';
  import Chargement from './Chargement.svelte';
  import Confirmation from './Confirmation.svelte';
  import DocFrise from './DocFrise.svelte';
  import Etiquette from './Etiquette.svelte';
  import Icone from './Icone.svelte';
  import Montant from './Montant.svelte';
  import Repli from './Repli.svelte';
  import Vide from './Vide.svelte';

  let {
    id,
    societes,
    clients,
    retour,
    onchange,
    onouvrir,
    onferme
  }: {
    id: number | null;
    societes: SocieteEmettrice[];
    clients: ClientFacture[];
    retour: string;
    /** La liste doit se relire (enregistrée, émise, supprimée…). */
    onchange: () => void;
    onouvrir: (id: number) => void;
    onferme: () => void;
  } = $props();

  type FormLigne = { designation: string; detail: string; quantite: string; unite: string; prix: string; taux: string };
  type Form = {
    societe_id: string;
    client_id: string;
    date_facture: string;
    date_echeance: string;
    conditions: string;
    categorie: CategorieOperation;
    autoliquidation: boolean;
    periode_debut: string;
    periode_fin: string;
    mentions: string;
    lignes: FormLigne[];
  };

  const aujourdhui = () => {
    const d = new Date();
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  };
  const ligneVide = (): FormLigne => ({ designation: '', detail: '', quantite: '1', unite: '', prix: '', taux: '20' });
  const emettrices = $derived(societes.filter((s) => s.emettrice && !s.archivee));
  const CATEGORIES: { valeur: string; libelle: string }[] = [
    { valeur: 'service', libelle: 'Prestation de services' },
    { valeur: 'livraison', libelle: 'Livraison de biens' },
    { valeur: 'mixte', libelle: 'Livraison et services' }
  ];

  let fiche = $state<FicheFactureEmise | null>(null);
  let f = $state<Form>(formVide());
  let charge = $state(false);
  let erreurChargement = $state('');
  let erreur = $state('');
  let info = $state('');
  let enCours = $state(false);
  let version = $state(0);
  let dlgEmettre = $state(false);
  let dlgSupprimer = $state(false);
  let dlgAvoir = $state(false);

  function formVide(): Form {
    return {
      societe_id: '',
      client_id: '',
      date_facture: aujourdhui(),
      date_echeance: '',
      conditions: '',
      categorie: 'service',
      autoliquidation: false,
      periode_debut: '',
      periode_fin: '',
      mentions: '',
      lignes: [ligneVide()]
    };
  }
  const chaine = (n: number) => String(n).replace('.', ',');
  function formDe(x: FicheFactureEmise): Form {
    return {
      societe_id: String(x.societe_id),
      client_id: String(x.client_id),
      date_facture: x.date_facture,
      date_echeance: x.date_echeance ?? '',
      conditions: x.conditions === 'À réception' ? '' : x.conditions,
      categorie: x.categorie,
      autoliquidation: x.autoliquidation,
      periode_debut: x.periode_debut ?? '',
      periode_fin: x.periode_fin ?? '',
      mentions: x.mentions ?? '',
      lignes: x.lignes.map((l) => ({
        designation: l.designation,
        detail: l.detail ?? '',
        quantite: chaine(l.quantite),
        unite: l.unite ?? '',
        prix: chaine(l.prix_unitaire_ht),
        taux: chaine(l.taux_tva)
      }))
    };
  }

  async function lire(cible: number | null) {
    erreur = '';
    info = '';
    erreurChargement = '';
    if (cible === null) {
      fiche = null;
      f = formVide();
      const premiere = emettriceParDefaut();
      if (premiere) f.societe_id = String(premiere.id);
      charge = true;
      return;
    }
    charge = false;
    try {
      const x = await api.get<FicheFactureEmise>(`/api/facturation/factures/${cible}`);
      if (cible !== id) return;
      fiche = x;
      f = formDe(x);
      version++;
      charge = true;
    } catch (e) {
      if (cible !== id) return;
      erreurChargement = message(e);
      charge = true;
    }
  }
  $effect(() => {
    const cible = id;
    untrack(() => void lire(cible));
  });
  /** Émetteur d'une nouvelle facture : la société choisie en haut si elle émet, sinon la première. */
  function emettriceParDefaut() {
    return emettrices.find((s) => s.id === societeChoisie.id) ?? emettrices[0];
  }
  // Nouvelle facture : la société par défaut dès que la liste arrive.
  $effect(() => {
    const d = emettriceParDefaut();
    if (id === null && !f.societe_id && d) f.societe_id = String(d.id);
  });

  let edition = $derived(id === null || !!fiche?.modifiable);
  let societe = $derived(societes.find((s) => String(s.id) === f.societe_id));
  let client = $derived(clients.find((c) => String(c.id) === f.client_id));
  let apercu = $derived(totaux(f.lignes.map((l) => ({ quantite: nombre(l.quantite), prix_unitaire_ht: nombre(l.prix), taux_tva: nombre(l.taux) }))));
  let numeroPrevu = $derived(societe ? prochainNumero(societe, f.date_facture, fiche?.type ?? 'facture') : null);

  function corps(): EntreeFacture | null {
    const c = Number(f.client_id);
    const s = Number(f.societe_id);
    if (!s) return (erreur = 'Choisissez la société qui émet la facture.'), null;
    if (!c) return (erreur = 'Choisissez le client.'), null;
    for (const [i, l] of f.lignes.entries()) {
      if ([l.quantite, l.prix, l.taux].some((v) => Number.isNaN(nombre(v)))) {
        return (erreur = `Ligne ${i + 1} : un nombre est illisible.`), null;
      }
    }
    return {
      societe_id: s,
      client_id: c,
      nature: fiche?.nature ?? 'libre',
      categorie: f.categorie,
      date_facture: f.date_facture,
      date_echeance: f.date_echeance || null,
      conditions: f.conditions || null,
      periode_debut: f.periode_debut || null,
      periode_fin: f.periode_fin || null,
      autoliquidation: f.autoliquidation,
      mentions: f.mentions || null,
      lignes: f.lignes.map((l) => ({
        designation: l.designation,
        detail: l.detail || null,
        quantite: nombre(l.quantite),
        unite: l.unite || null,
        prix_unitaire_ht: nombre(l.prix),
        taux_tva: f.autoliquidation ? 0 : nombre(l.taux)
      }))
    };
  }

  /** Enregistre le brouillon (création ou remplacement) ; rend la fiche, ou `null` si refusé. */
  async function enregistrer(): Promise<FicheFactureEmise | null> {
    erreur = '';
    const c = corps();
    if (!c) return null;
    try {
      const x = id === null ? await api.post<FicheFactureEmise>('/api/facturation/factures', c) : await api.put<FicheFactureEmise>(`/api/facturation/factures/${id}`, c);
      fiche = x;
      f = formDe(x);
      version++;
      onchange();
      return x;
    } catch (e) {
      erreur = message(e);
      return null;
    }
  }
  async function actionEnregistrer() {
    enCours = true;
    const x = await enregistrer();
    enCours = false;
    if (!x) return;
    if (id === null) onouvrir(x.id);
    else info = 'Brouillon enregistré.';
  }
  async function actionEmettre() {
    enCours = true;
    try {
      if (!(await enregistrer())) return;
      const x = await api.post<FicheFactureEmise>(`/api/facturation/factures/${fiche!.id}/emettre`);
      fiche = x;
      f = formDe(x);
      version++;
      info = `Facture ${x.numero} émise.`;
      onchange();
      if (id === null) onouvrir(x.id);
    } catch (e) {
      erreur = message(e);
    } finally {
      enCours = false;
    }
  }
  async function actionSupprimer() {
    try {
      await api.del(`/api/facturation/factures/${id}`);
      onchange();
      onferme();
    } catch (e) {
      erreur = message(e);
    }
  }
  async function actionAvoir() {
    try {
      const a = await api.post<FicheFactureEmise>(`/api/facturation/factures/${id}/avoir`);
      onchange();
      onouvrir(a.id);
    } catch (e) {
      erreur = message(e);
    }
  }

  function ajouterLigne() {
    f.lignes.push(ligneVide());
  }
  function retirerLigne(i: number) {
    f.lignes.splice(i, 1);
    if (!f.lignes.length) f.lignes.push(ligneVide());
  }

  let envoi = $state<ReturnType<typeof FactureEnvoi>>();
  let enchainement = $state<ReturnType<typeof EmettreEnvoyer>>();
  /** « Émettre et envoyer… » : le brouillon est d'abord enregistré, puis la confirmation unique s'ouvre. */
  async function ouvrirEnchainement() {
    if (!fiche) return;
    enCours = true;
    try {
      const x = await enregistrer();
      if (x) await enchainement?.ouvrir(x.id);
    } finally {
      enCours = false;
    }
  }
  async function enchaine(texte: string, envoiDemande: boolean) {
    await lire(id);
    if (envoiDemande) info = texte;
    else erreur = texte;
    onchange();
  }
  let urlPdf = $derived(id === null ? '' : `/api/facturation/factures/${id}/pdf`);
  let actions = $derived(
    fiche
      ? barreActions(fiche, {
          enCours,
          enregistrer: () => void actionEnregistrer(),
          emettre: ouvrirEmission,
          emettreEnvoyer: () => void ouvrirEnchainement(),
          supprimer: () => (dlgSupprimer = true),
          creerAvoir: () => (dlgAvoir = true),
          telecharger: urlPdf,
          envoyer: () => envoi?.ouvrirEnvoi(),
          marquerPayee: () => envoi?.ouvrirPaiement()
        })
      : null
  );
  /** « Émettre… » : sans numéro prévisible, la confirmation ne s'ouvre pas et dit pourquoi. */
  function ouvrirEmission() {
    erreur = '';
    if (!societe) return void (erreur = 'Choisissez la société qui émet la facture.');
    if (!client) return void (erreur = 'Choisissez le client.');
    if (!numeroPrevu) {
      erreur = `Le dernier numéro de ${societe.raison_sociale} n’est pas réglé pour ${f.date_facture.slice(0, 4)} : Réglages > Facturation.`;
      return;
    }
    dlgEmettre = true;
  }
  let barre = $derived.by(() => {
    if (id === null) {
      return {
        principal: { libelle: 'Enregistrer le brouillon', onclick: () => void actionEnregistrer(), enCours },
        secondaires: [{ libelle: 'Annuler', href: retour }]
      };
    }
    if (!actions) return null;
    return actions;
  });
  const titre = $derived(fiche ? nomFacture(fiche) : 'Nouvelle facture');
</script>

<div class="fa-cadre">
  {#if fiche}<DocFrise etapes={etapesFacture(fiche)} onetape={() => {}} />{/if}
  <div class="volet-b fa-corps">
    <section class="fa-fiche" aria-label="Facture">
      <div class="contenu-fiche avec-barre">
        <a class="retour tel-seul" href={retour}><Icone nom="gauche" />Factures émises</a>
        {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}
        {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
        {#if erreurChargement}
          <Bandeau ton="erreur">
            {erreurChargement}
            {#snippet action()}<a class="btn sm" href={retour}>Retour à la liste</a>{/snippet}
          </Bandeau>
        {:else if !charge}
          <Chargement texte="Chargement de la facture" />
        {:else}
          <div class="fa-tete">
            <h1>{fiche ? (fiche.client) : client?.raison_sociale || 'Nouvelle facture'}</h1>
            <p class="fa-sous">
              {#if fiche}
                <span class="num">{titre}</span> · {fiche.type === 'avoir' ? 'Avoir' : 'Facture'} {libelleNature(fiche.nature)} · {fiche.societe}
                <Etiquette ton={tonStatut(fiche.statut)}>{libelleStatut(fiche.statut)}</Etiquette>
              {:else}
                Brouillon de facture : modifiable, sans numéro.
              {/if}
            </p>
          </div>

          {#if edition}
            <Bandeau ton="attention">
              {#if numeroPrevu}Brouillon : modifiable, sans numéro. Elle recevra le <span class="num">{numeroPrevu}</span> à l’émission.{:else if societe}Le dernier numéro de {societe.raison_sociale} n’est pas réglé pour {f.date_facture.slice(0, 4)} (<a href="/reglages/facturation">Réglages &gt; Facturation</a>).{:else}Brouillon : modifiable, sans numéro.{/if}
            </Bandeau>

            <div class="fa-champs">
              <Champ libelle="Émetteur" type="select" bind:valeur={f.societe_id} options={[{ valeur: '', libelle: 'Choisir…' }, ...emettrices.map((s) => ({ valeur: String(s.id), libelle: s.raison_sociale }))]} aide={emettrices.length ? undefined : 'Aucune société n’émet : Réglages > Facturation.'} />
              <Champ libelle="Client" type="select" bind:valeur={f.client_id} options={[{ valeur: '', libelle: 'Choisir…' }, ...clients.filter((c) => !c.archive || String(c.id) === f.client_id).map((c) => ({ valeur: String(c.id), libelle: c.raison_sociale }))]} aide={clients.length ? undefined : 'Aucun client : créez-le dans Clients.'} />
              <Champ libelle="Date de facture" type="date" bind:valeur={f.date_facture} />
              <Champ libelle="Échéance" type="date" bind:valeur={f.date_echeance} aide="Vide : à réception." />
              <Champ libelle="Catégorie d’opérations" type="select" bind:valeur={f.categorie} options={CATEGORIES} />
              <Champ libelle="Conditions de règlement" bind:valeur={f.conditions} placeholder="À réception" />
            </div>
            <label class="case">
              <input type="checkbox" bind:checked={f.autoliquidation} />
              <span>Autoliquidation de la TVA<span class="aide">Toutes les lignes à 0 %, mention « Autoliquidation - art. 283-2 sexies du CGI » ; le n° de TVA du client est obligatoire.</span></span>
            </label>

            <div class="fa-lignes">
              {#each f.lignes as l, i (i)}
                <div class="fa-l">
                  <Champ libelle="Désignation" bind:valeur={l.designation} />
                  <Champ libelle="Détail sous la ligne (facultatif)" type="textarea" bind:valeur={l.detail} />
                  <div class="fa-l-n">
                    <Champ libelle="Quantité" bind:valeur={l.quantite} inputmode="decimal" mono />
                    <Champ libelle="Unité" bind:valeur={l.unite} placeholder="T, h…" />
                    <Champ libelle="PU HT" bind:valeur={l.prix} inputmode="decimal" mono />
                    <Champ libelle="TVA %" bind:valeur={l.taux} inputmode="decimal" mono desactive={f.autoliquidation} />
                  </div>
                  <div class="fa-l-f">
                    <span class="t2">Total HT <Montant valeur={Math.round(nombre(l.quantite) * nombre(l.prix) * 100) / 100 || 0} /></span>
                    <button type="button" class="lien-a" onclick={() => retirerLigne(i)}>Retirer la ligne</button>
                  </div>
                </div>
              {/each}
              <button type="button" class="btn sm" onclick={ajouterLigne}><Icone nom="plus" />Ajouter une ligne</button>
            </div>

            <div class="replis">
              <Repli titre="Période et mentions" resume={f.periode_debut || f.mentions ? 'renseignées' : 'facultatives'}>
                <div class="fa-champs">
                  <Champ libelle="Période : début" type="date" bind:valeur={f.periode_debut} />
                  <Champ libelle="Période : fin" type="date" bind:valeur={f.periode_fin} />
                </div>
                <Champ libelle="Mention libre" type="textarea" bind:valeur={f.mentions} aide="Imprimée sur la facture, sous le tableau." />
              </Repli>
            </div>

            {@render totauxBloc(apercu.parTaux.map((x) => ({ taux: x.taux, base: x.base, tva: x.tva })), apercu.ht, apercu.tva, apercu.ttc, 'Aperçu, recalculé à l’enregistrement')}
          {:else if fiche}
            <dl class="fa-lecture">
              <dt>Émetteur</dt><dd>{fiche.societe}</dd>
              <dt>Client</dt><dd>{fiche.client}</dd>
              <dt>Date</dt><dd class="num">{dateFr(fiche.date_facture)}</dd>
              <dt>Échéance</dt><dd>{fiche.date_echeance ? dateFr(fiche.date_echeance) : fiche.conditions}</dd>
              {#if fiche.periode_debut}<dt>Période</dt><dd class="num">{dateFr(fiche.periode_debut)} au {fiche.periode_fin ? dateFr(fiche.periode_fin) : '…'}</dd>{/if}
              {#if fiche.avoir_de}<dt>Avoir de</dt><dd><a href="{retour}?id={fiche.avoir_de}" class="num">{fiche.avoir_de_numero}</a></dd>{/if}
            </dl>
            {#if fiche.autoliquidation}<Bandeau ton="info">Autoliquidation de la TVA (art. 283-2 sexies du CGI).</Bandeau>{/if}
            <div class="fa-lignes">
              {#each fiche.lignes as l (l.id)}
                <div class="fa-l lecture">
                  <div class="fa-l-t"><b>{l.designation}</b><Montant valeur={l.total_ht} /></div>
                  {#if l.detail}<p class="fa-detail">{l.detail}</p>{/if}
                  <p class="t2"><span class="num">{chaine(l.quantite)}</span>{l.unite ? ` ${l.unite}` : ''} × <Montant valeur={l.prix_unitaire_ht} /> · TVA <span class="num">{chaine(l.taux_tva)} %</span></p>
                </div>
              {/each}
            </div>
            {@render totauxBloc(fiche.par_taux, fiche.total_ht, fiche.total_tva, fiche.total_ttc, '')}
            {#if fiche.mentions}<p class="t2">{fiche.mentions}</p>{/if}
            {#if fiche.avoirs.length}
              <p class="t2">
                Avoirs :
                {#each fiche.avoirs as a (a.id)}<a class="num" href="{retour}?id={a.id}">{a.numero ?? 'brouillon'}</a>{' '}{/each}
              </p>
            {/if}
          {/if}

          {#if fiche}
            <FactureEnvoi bind:this={envoi} factureId={fiche.id} statut={fiche.statut} onchange={() => lire(id)} />
            <div class="replis">
              <Repli titre="Journal" resume="{fiche.journal.length} action{fiche.journal.length > 1 ? 's' : ''}">
                <ul class="fa-journal">
                  {#each fiche.journal as j (j.id)}
                    <li><span class="num">{j.le.slice(0, 16).replace('T', ' ')}</span> {j.action}{j.par ? `, ${j.par}` : ''}</li>
                  {/each}
                </ul>
                {#if fiche.pdf_sha256}<p class="t2 petit">PDF figé, SHA-256 <span class="num">{fiche.pdf_sha256.slice(0, 16)}…</span></p>{/if}
              </Repli>
            </div>
          {/if}
        {/if}
      </div>
      {#if barre && charge && !erreurChargement}
        <BarreAction principal={barre.principal} secondaires={barre.secondaires} />
      {/if}
    </section>

    <section class="apercu-zone fa-apercu" aria-label="PDF de la facture">
      <div class="apercu-barre">
        {#if fiche}<span class="num">{titre}</span>{:else}<span>Aperçu</span>{/if}
        {#if id !== null}
          <div class="outils">
            <a class="outil" href={urlPdf} target="_blank" rel="noopener"><Icone nom="ouvrir" />Ouvrir</a>
            <a class="outil" href={urlPdf} download><Icone nom="telecharger" />PDF</a>
          </div>
        {/if}
      </div>
      {#if id === null}
        <Vide icone="fichier" titre="Pas encore de PDF" texte="L’aperçu apparaît à l’enregistrement du brouillon." />
      {:else if charge && !erreurChargement}
        {#key version}
          <div class="apercu-cadre en-carte"><iframe class="page-carte" title="PDF de {titre}" src="{urlPdf}#toolbar=0&navpanes=0&view=FitH"></iframe></div>
        {/key}
      {/if}
    </section>
  </div>
</div>

{#snippet totauxBloc(parTaux: { taux: number; tva: number }[], ht: number, tva: number, ttc: number, note: string)}
  <div class="fa-totaux">
    <div><span>Total HT</span><Montant valeur={ht} /></div>
    {#each parTaux as t (t.taux)}
      <div><span>TVA <span class="num">{chaine(t.taux)} %</span></span><Montant valeur={t.tva} /></div>
    {/each}
    <div class="ttc"><span>Total TTC</span><Montant valeur={ttc} /></div>
    {#if note}<p class="t2 petit">{note}</p>{/if}
  </div>
{/snippet}

<EmettreEnvoyer bind:this={enchainement} onfait={(r) => enchaine(r.texte, r.envoiDemande)} />
<Confirmation bind:ouvert={dlgEmettre} titre="Émettre cette facture ?" libelle="Émettre" onconfirmer={actionEmettre}>
  <p>
    Elle recevra le numéro <b class="num">{numeroPrevu}</b> ({societe?.raison_sociale}). Le PDF Factur-X est alors figé : plus aucune modification, une erreur se corrige par un avoir.
  </p>
</Confirmation>
<Confirmation bind:ouvert={dlgSupprimer} titre="Supprimer ce brouillon ?" libelle="Supprimer" danger onconfirmer={actionSupprimer}>
  <p>Le brouillon n’a pas de numéro : sa suppression ne laisse aucun trou dans la suite.</p>
</Confirmation>
<Confirmation bind:ouvert={dlgAvoir} titre="Créer un avoir ?" libelle="Créer l’avoir" onconfirmer={actionAvoir}>
  <p>Un brouillon d’avoir reprend les lignes de la facture {fiche?.numero}. Retouchez-le pour un avoir partiel, puis émettez-le : il prend son numéro dans la même suite.</p>
</Confirmation>

<style>
  .fa-cadre {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
  }
  .fa-corps {
    overflow: hidden;
  }
  .fa-fiche {
    flex: none;
    width: 600px;
    max-width: calc(100% - 360px);
    min-height: 0;
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--line);
    background: var(--white);
  }
  .fa-fiche :global(.contenu-fiche) {
    flex: 1;
    width: auto;
    border-left: 0;
    padding: var(--e6);
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    overflow: auto;
  }
  .fa-fiche :global(.bandeau) {
    margin: 0;
  }
  .fa-fiche :global(.barre-action) {
    padding: var(--e4) var(--e6);
  }
  .fa-apercu {
    flex: 1;
  }
  .fa-tete h1 {
    margin: 0;
    font-size: 22px;
    line-height: 1.2;
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .fa-sous {
    margin: var(--e1) 0 0;
    font-size: 15px;
    color: var(--text2);
  }
  .fa-champs {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--e3) var(--e4);
  }
  .fa-lignes {
    display: flex;
    flex-direction: column;
    gap: var(--e3);
    align-items: flex-start;
  }
  .fa-l {
    align-self: stretch;
    display: flex;
    flex-direction: column;
    gap: var(--e3);
    padding: var(--e4);
    border: 1px solid var(--line);
    border-radius: var(--r3);
  }
  .fa-l.lecture {
    gap: var(--e1);
    padding: 0 0 var(--e3);
    border: 0;
    border-bottom: 1px solid var(--line-faint);
    border-radius: 0;
  }
  .fa-l-n {
    display: grid;
    grid-template-columns: 1fr 1fr 1.3fr 0.8fr;
    gap: var(--e3);
  }
  .fa-l-f,
  .fa-l-t {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: var(--e3);
  }
  .fa-l-t {
    font-size: 17px;
  }
  .fa-detail,
  .fa-l p {
    margin: 0;
  }
  .fa-detail {
    font-size: 15px;
    color: var(--text2);
    white-space: pre-line;
  }
  .fa-lecture {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: var(--e2) var(--e5);
    margin: 0;
  }
  .fa-lecture dt {
    color: var(--text2);
  }
  .fa-lecture dd {
    margin: 0;
  }
  .fa-totaux {
    display: flex;
    flex-direction: column;
    gap: var(--e2);
    padding-top: var(--e3);
    border-top: 1px solid var(--line);
  }
  .fa-totaux > div {
    display: flex;
    justify-content: space-between;
  }
  .fa-totaux .ttc {
    font-size: 17px;
    font-weight: 650;
    color: var(--accent-ink, var(--accent));
  }
  .fa-totaux p {
    margin: 0;
  }
  .fa-journal {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: var(--e1);
    font-size: 15px;
  }
  @media (max-width: 1200px) {
    .fa-corps {
      flex-direction: column-reverse;
      overflow: auto;
    }
    .fa-fiche {
      width: auto;
      max-width: none;
      border-right: 0;
    }
    .fa-apercu {
      min-height: 480px;
      flex: none;
    }
  }
  @media (max-width: 760px) {
    .fa-champs,
    .fa-l-n {
      grid-template-columns: 1fr 1fr;
    }
  }
  .lien-a {
    border: 0;
    background: none;
    padding: 0;
    font: inherit;
    font-size: 15px;
    font-weight: 500;
    color: var(--accent);
    cursor: pointer;
    white-space: nowrap;
  }
  .lien-a:hover {
    color: var(--accent-ink);
    text-decoration: underline;
  }
</style>
