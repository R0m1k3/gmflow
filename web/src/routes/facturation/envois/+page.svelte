<script lang="ts">
  // Facturation > Journal d'envoi : les envois de factures (mail au client, dépôt Dext/Yooz,
  // essai) et leur résultat, les échecs d'abord, avec « Relancer » ; puis l'envoi groupé des
  // factures émises pas encore parties (rattrapage : « Envoyer les 12 factures sélectionnées »).
  // Rien ne part sans la confirmation du dialogue. Réservé aux administrateurs.
  import { api, message, requete, sonder } from '#lib/api.ts';
  import { societe } from '#lib/societe.svelte.ts';
  import { libelleCanal, libelleEtatEnvoi, tonEtatEnvoi } from '#lib/facturationEnvoi.ts';
  import { dateSimple, quand } from '#lib/format.ts';
  import type { EnvoiFactureLigne, ReponseGroupeFacture, ResumeFactureEmise } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Chargement from '#lib/ui/Chargement.svelte';
  import Confirmation from '#lib/ui/Confirmation.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import Montant from '#lib/ui/Montant.svelte';
  import Vide from '#lib/ui/Vide.svelte';

  let envois = $state<EnvoiFactureLigne[] | null>(null);
  let aEnvoyer = $state<ResumeFactureEmise[] | null>(null);
  let erreur = $state('');
  let info = $state('');
  let filtre = $state<'tous' | 'erreur'>('erreur');
  let choisies = $state<Record<number, boolean>>({});

  async function charger() {
    // Facturation séparée par société : envois et factures de la société choisie en haut.
    const s = societe.id;
    const [e, f] = await Promise.all([
      api.get<EnvoiFactureLigne[]>(`/api/facturation/envois${requete({ limite: 200, societe_id: s })}`),
      api.get<ResumeFactureEmise[]>(`/api/facturation/factures${requete({ statut: 'emise', societe_id: s })}`)
    ]);
    if (s !== societe.id) return;
    envois = e;
    aEnvoyer = f.filter((x) => x.type === 'facture' || x.type === 'avoir');
    if (filtre === 'erreur' && !e.some((x) => x.etat === 'erreur')) filtre = 'tous';
  }
  $effect(() => {
    void societe.id;
    // Une facture cochée d'une autre société ne doit jamais partir dans un envoi groupé.
    choisies = {};
    charger().catch((e) => (erreur = message(e)));
    // Les envois en cours se terminent côté worker : on relit tant qu'il en reste.
    return sonder(async () => {
      await charger();
      if (!envois?.some((e) => e.etat === 'attente' || e.etat === 'en_cours')) return false;
    }, 3000);
  });

  let vus = $derived((envois ?? []).filter((e) => filtre === 'tous' || e.etat === 'erreur'));
  let nbErreurs = $derived((envois ?? []).filter((e) => e.etat === 'erreur').length);
  let ids = $derived((aEnvoyer ?? []).filter((f) => choisies[f.id]).map((f) => f.id));

  // --- Relance --------------------------------------------------------------------------------
  let relanceOuvert = $state(false);
  let relance = $state<EnvoiFactureLigne | null>(null);
  let erreurDlg = $state('');
  function demanderRelance(e: EnvoiFactureLigne) {
    relance = e;
    erreurDlg = '';
    relanceOuvert = true;
  }
  async function relancer() {
    if (!relance) return;
    try {
      await api.post(`/api/facturation/envois/${relance.id}/relancer`, { confirme: true });
      info = 'Envoi relancé';
      await charger();
    } catch (e) {
      erreurDlg = message(e);
      throw e;
    }
  }

  // --- Envoi groupé ---------------------------------------------------------------------------
  let groupeOuvert = $state(false);
  let canaux = $state({ client: true, depotVente: true, depotAchat: false });
  let resultats = $state<ReponseGroupeFacture['resultats']>([]);
  function demanderGroupe() {
    erreurDlg = '';
    resultats = [];
    groupeOuvert = true;
  }
  async function envoyerGroupe() {
    try {
      const r = await api.post<ReponseGroupeFacture>('/api/facturation/envois', {
        confirme: true,
        facture_ids: ids,
        client: canaux.client,
        depot_vente: canaux.depotVente,
        depot_achat: canaux.depotAchat
      });
      const refus = r.resultats.filter((x) => x.erreur);
      info = `${r.resultats.length - refus.length} facture${r.resultats.length - refus.length > 1 ? 's' : ''} en cours d’envoi`;
      resultats = refus;
      choisies = {};
      await charger();
      if (refus.length) {
        erreurDlg = refus.map((x) => `${numeroDe(x.facture_id)} : ${x.erreur}`).join('\n');
        throw new Error(erreurDlg);
      }
    } catch (e) {
      erreurDlg ||= message(e);
      throw e;
    }
  }
  const numeroDe = (id: number) => aEnvoyer?.find((f) => f.id === id)?.numero ?? `n° ${id}`;
</script>

<div class="page">
  <p class="retour-fa"><a href="/facturation/factures">‹ Factures émises</a></p>
  <div class="page-h">
    <h1>Journal d’envoi</h1>
    <p class="lead">Mails aux clients et dépôts Dext/Yooz des factures émises. Rien ne part sans confirmation.</p>
  </div>

  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}

  {#if !envois || !aEnvoyer}
    {#if !erreur}<Chargement />{/if}
  {:else}
    <section class="sec" id="a-envoyer">
      <div class="sec-h">
        <h2>Émises, pas encore envoyées</h2><span class="num">{aEnvoyer.length}</span>
        {#if ids.length}
          <button type="button" class="btn sm principal" onclick={demanderGroupe}>
            Envoyer {ids.length === 1 ? 'la facture sélectionnée' : `les ${ids.length} factures sélectionnées`}
          </button>
        {/if}
      </div>
      {#if !aEnvoyer.length}
        <Vide compact titre="Tout est parti" texte="Chaque facture émise a été envoyée." />
      {/if}
      {#each aEnvoyer as f (f.id)}
        <label class="ligne case-ligne">
          <input type="checkbox" bind:checked={choisies[f.id]} aria-label="Choisir {f.numero}" />
          <div class="a"><span class="num">{f.numero}</span> {f.client}</div>
          <div class="r"><Montant valeur={f.total_ttc} /></div>
          <div class="b">{f.societe}, du {dateSimple(f.date_facture)}</div>
        </label>
      {/each}
    </section>

    <section class="sec" id="envois">
      <div class="sec-h">
        <h2>Envois</h2><span class="num">{vus.length}</span>
        <span class="sp"></span>
        <button type="button" class="btn sm" class:principal={false} aria-pressed={filtre === 'erreur'} onclick={() => (filtre = filtre === 'erreur' ? 'tous' : 'erreur')}>
          {filtre === 'erreur' ? 'Voir tous les envois' : `Voir les échecs (${nbErreurs})`}
        </button>
      </div>
      {#if !vus.length}
        <Vide compact titre={filtre === 'erreur' ? 'Aucun échec' : 'Aucun envoi'} texte="Les envois apparaissent ici dès le premier clic." />
      {/if}
      {#each vus as e (e.id)}
        <div class="ligne bloc">
          <div class="a">
            {#if e.facture_numero}<span class="num">{e.facture_numero}</span>{:else}Essai{/if}
            {e.client}
            <Etiquette ton={tonEtatEnvoi(e.etat)} point>{libelleEtatEnvoi(e.etat)}</Etiquette>
          </div>
          <div class="b">
            {libelleCanal(e.canal)} :
            {#if e.adresse_depot}{e.adresse_depot}{:else}{e.destinataires.join(', ')}{/if}
          </div>
          {#if e.message}<div class="b detail-brut">{e.message}</div>{/if}
          <div class="r2">{quand(e.termine_le ?? e.demande_le)}{#if e.par}, {e.par}{/if}</div>
          {#if e.etat === 'erreur'}
            <div class="r"><button type="button" class="btn sm" onclick={() => demanderRelance(e)}>Relancer</button></div>
          {/if}
        </div>
      {/each}
    </section>
  {/if}
</div>

<Confirmation bind:ouvert={relanceOuvert} titre="Relancer cet envoi ?" libelle="Relancer" onconfirmer={relancer}>
  {#if relance}
    <p>{libelleCanal(relance.canal)}, {relance.facture_numero ?? 'essai'} : le même message repart, avec les mêmes pièces jointes (facture + appel pour un rachat TTM).</p>
    {#if relance.message?.includes('état inconnu')}
      <Bandeau ton="attention">L’envoi précédent a été interrompu : vérifiez qu’il n’est pas déjà arrivé avant de relancer.</Bandeau>
    {/if}
    {#if erreurDlg}<p class="erreur-dlg" role="alert">{erreurDlg}</p>{/if}
  {/if}
</Confirmation>

<Confirmation
  bind:ouvert={groupeOuvert}
  titre="Envoyer {ids.length} facture{ids.length > 1 ? 's' : ''} ?"
  libelle="Envoyer"
  desactive={!canaux.client && !canaux.depotVente && !canaux.depotAchat}
  onconfirmer={envoyerGroupe}
>
  <p>
    Chaque facture part avec le message du modèle de son client. Une facture de rachat TTM part avec le PDF de son appel en
    pièce jointe séparée (Pièces jointes : facture + appel) ; au dépôt Dext/Yooz, la facture seule (l’appel est sa page 2).
  </p>
  <div class="canaux">
    <label class="case"><input type="checkbox" bind:checked={canaux.client} /> <span>Mail au client</span></label>
    <label class="case"><input type="checkbox" bind:checked={canaux.depotVente} /> <span>Dépôt Dext/Yooz de l’émetteur (vente)</span></label>
    <label class="case"><input type="checkbox" bind:checked={canaux.depotAchat} /> <span>Dépôt Dext/Yooz de la société cliente (achat)</span></label>
  </div>
  {#if erreurDlg}<p class="erreur-dlg" role="alert">{erreurDlg}</p>{/if}
</Confirmation>

<style>
  .retour-fa {
    margin: 0 0 var(--e2);
    font-size: 15px;
  }
  .case-ligne {
    cursor: pointer;
  }
  .canaux {
    display: grid;
    gap: var(--e2);
    margin-top: var(--e3);
  }
  .erreur-dlg {
    margin-top: var(--e3);
    color: var(--err-ink);
    white-space: pre-line;
  }
</style>
