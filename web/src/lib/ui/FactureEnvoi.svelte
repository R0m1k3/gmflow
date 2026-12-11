<script lang="ts">
  // Envoi d'une facture émise : dialogues Envoyer et Marquer payée, journal de ses envois (relance
  // d'un envoi en échec). Dans la fiche, les boutons sont ceux de la barre d'actions
  // (ACTIONS_FACTURE) qui appellent `ouvrirEnvoi()` et `ouvrirPaiement()` ; `boutons` affiche les
  // siens pour un usage hors de la fiche :
  //   <FactureEnvoi bind:this={envoi} factureId={f.id} statut={f.statut} onchange={recharger} />
  // Rien ne part sans la confirmation de ce dialogue ; jamais automatiquement. Un brouillon, une
  // facture annulée : rien n'est affiché. API : /api/facturation/factures/{id}/envoi, /paiement.
  import { api, message, sonder } from '#lib/api.ts';
  import { aujourdhui, enAdresses, adresses, envoyable, libelleCanal, libelleEtatEnvoi, tonEtatEnvoi } from '#lib/facturationEnvoi.ts';
  import { dateSimple, quand } from '#lib/format.ts';
  import type { ApercuEnvoiFacture, DemandeEnvoiFacture, DemandePaiementFacture } from '#lib/types.ts';
  import Bandeau from './Bandeau.svelte';
  import Champ from './Champ.svelte';
  import Confirmation from './Confirmation.svelte';
  import Etiquette from './Etiquette.svelte';
  import Montant from './Montant.svelte';

  let {
    factureId,
    statut,
    onchange,
    boutons = false
  }: { factureId: number; statut: string; onchange?: () => void | Promise<void>; boutons?: boolean } = $props();

  let a = $state<ApercuEnvoiFacture | null>(null);
  let erreur = $state('');
  let info = $state('');

  async function charger() {
    a = await api.get<ApercuEnvoiFacture>(`/api/facturation/factures/${factureId}/envoi`);
  }
  $effect(() => {
    void factureId;
    void statut;
    a = null;
    erreur = '';
    if (!envoyable(statut) && statut !== 'annulee') return;
    charger().catch((e) => (erreur = message(e)));
  });

  // Tant qu'un envoi est en attente ou en cours, on relit le journal (le worker écrit le résultat).
  let enCoursEnvoi = $derived(a?.envois.some((e) => e.etat === 'attente' || e.etat === 'en_cours') ?? false);
  $effect(() => {
    if (!enCoursEnvoi) return;
    return sonder(async () => {
      await charger();
      if (!a?.envois.some((e) => e.etat === 'attente' || e.etat === 'en_cours')) {
        await onchange?.();
        return false;
      }
    }, 2000);
  });

  // --- Envoi ---------------------------------------------------------------------------------
  let envoiOuvert = $state(false);
  let f = $state({
    client: true,
    depotVente: false,
    depotAchat: false,
    renvoyer: false,
    destinataires: '',
    copie: '',
    objet: '',
    corps: ''
  });
  let erreurEnvoi = $state('');
  let essaiA = $state('');
  let essaiInfo = $state('');

  let dejaParti = $derived((canal: string) => a?.envois.some((e) => e.canal === canal && e.etat !== 'erreur') ?? false);

  export function ouvrirEnvoi() {
    if (!a) return;
    erreurEnvoi = '';
    essaiInfo = '';
    f = {
      client: !a.blocages.length && !dejaParti('client'),
      depotVente: !!a.depot_vente && !dejaParti('depot_vente'),
      depotAchat: a.depot_achat_propose && !dejaParti('depot_achat'),
      renvoyer: false,
      destinataires: enAdresses(a.message.destinataires),
      copie: enAdresses(a.message.copie),
      objet: a.message.objet,
      corps: a.message.corps
    };
    essaiA = a.essai_a ?? '';
    envoiOuvert = true;
  }

  let rienCoche = $derived(!f.client && !f.depotVente && !f.depotAchat);
  let refaire = $derived(
    (f.client && dejaParti('client')) || (f.depotVente && dejaParti('depot_vente')) || (f.depotAchat && dejaParti('depot_achat'))
  );

  async function envoyer() {
    erreurEnvoi = '';
    const corps: DemandeEnvoiFacture = {
      confirme: true,
      client: f.client,
      depot_vente: f.depotVente,
      depot_achat: f.depotAchat,
      renvoyer: f.renvoyer
    };
    if (f.client) {
      corps.destinataires = adresses(f.destinataires);
      corps.copie = adresses(f.copie);
      corps.objet = f.objet;
      corps.corps = f.corps;
    }
    try {
      await api.post(`/api/facturation/factures/${factureId}/envoi`, corps);
      info = 'Envoi demandé : le résultat apparaît dans la liste ci-dessous.';
      await charger();
    } catch (e) {
      erreurEnvoi = message(e);
      throw e;
    }
  }

  async function essayer() {
    erreurEnvoi = '';
    essaiInfo = '';
    try {
      await api.post(`/api/facturation/factures/${factureId}/envoi/essai`, { a: essaiA.trim() });
      essaiInfo = `Essai demandé : il part vers ${essaiA.trim()} et jamais vers le client.`;
      await charger();
    } catch (e) {
      erreurEnvoi = message(e);
    }
  }

  // --- Relance --------------------------------------------------------------------------------
  let relance = $state<{ id: number; canal: string; message: string | null } | null>(null);
  let relanceOuvert = $state(false);
  let erreurRelance = $state('');
  function demanderRelance(id: number, canal: string, msg: string | null) {
    relance = { id, canal, message: msg };
    erreurRelance = '';
    relanceOuvert = true;
  }
  async function relancer() {
    if (!relance) return;
    try {
      await api.post(`/api/facturation/envois/${relance.id}/relancer`, { confirme: true });
      await charger();
    } catch (e) {
      erreurRelance = message(e);
      throw e;
    }
  }

  // --- Paiement -------------------------------------------------------------------------------
  let paiementOuvert = $state(false);
  let datePaiement = $state(aujourdhui());
  let montantPaye = $state('');
  let erreurPaiement = $state('');
  export function ouvrirPaiement() {
    datePaiement = aujourdhui();
    montantPaye = a ? String(a.total_ttc).replace('.', ',') : '';
    erreurPaiement = '';
    paiementOuvert = true;
  }
  async function payer() {
    erreurPaiement = '';
    const m = montantPaye.trim().replace(/\s/g, '').replace(',', '.');
    const corps: DemandePaiementFacture = { date: datePaiement, montant: m ? Number(m) : null };
    if (m && !Number.isFinite(corps.montant)) {
      erreurPaiement = 'Montant illisible';
      throw new Error(erreurPaiement);
    }
    try {
      await api.post(`/api/facturation/factures/${factureId}/paiement`, corps);
      await onchange?.();
      await charger();
    } catch (e) {
      erreurPaiement = message(e);
      throw e;
    }
  }
  let annulationOuvert = $state(false);
  async function annulerPaiement() {
    try {
      await api.del(`/api/facturation/factures/${factureId}/paiement`);
      await onchange?.();
      await charger();
    } catch (e) {
      erreur = message(e);
      throw e;
    }
  }
</script>

{#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}

{#if a && envoyable(statut)}
  {#if boutons}
  <div class="envoi-actions pas-imprime">
    {#if statut === 'emise'}
      <button type="button" class="btn principal" onclick={ouvrirEnvoi}>Envoyer</button>
    {:else}
      <button type="button" class="btn" onclick={ouvrirEnvoi}>Renvoyer</button>
    {/if}
    {#if statut === 'emise' || statut === 'envoyee'}
      <button type="button" class="btn" onclick={ouvrirPaiement}>Marquer payée</button>
    {/if}
  </div>
  {/if}

  {#if statut === 'payee' && a.payee_le}
    <p class="envoi-paye">
      <Etiquette ton="ok" point>Payée</Etiquette>
      le <span class="num">{dateSimple(a.payee_le)}</span>, <Montant valeur={a.montant_paye} />
      <button type="button" class="lien-a" onclick={() => (annulationOuvert = true)}>Annuler le paiement</button>
    </p>
  {/if}
  {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}

  <section class="sec envoi-journal" aria-label="Envois">
    <div class="sec-h"><h2>Envois</h2><span class="num">{a.envois.length}</span></div>
    {#if !a.envois.length}
      <p class="muted envoi-vide">Rien n’est parti pour l’instant. L’envoi se fait au clic, après confirmation.</p>
    {/if}
    {#each a.envois as e (e.id)}
      <div class="ligne bloc envoi-ligne">
        <div class="a">
          {libelleCanal(e.canal)}
          <Etiquette ton={tonEtatEnvoi(e.etat)} point>{libelleEtatEnvoi(e.etat)}</Etiquette>
        </div>
        <div class="b">
          {#if e.canal === 'depot_vente' || e.canal === 'depot_achat'}
            {e.outil_depot ?? 'Dext/Yooz'} : {e.adresse_depot}
          {:else}
            {e.destinataires.join(', ')}{#if e.copie.length}, copie {e.copie.join(', ')}{/if}
          {/if}
        </div>
        {#if e.message}<div class="b envoi-message" class:echec={e.etat === 'erreur'}>{e.message}</div>{/if}
        <div class="r2">{quand(e.termine_le ?? e.demande_le)}{#if e.par}, {e.par}{/if}</div>
        {#if e.etat === 'erreur'}
          <div class="r"><button type="button" class="btn sm" onclick={() => demanderRelance(e.id, e.canal, e.message)}>Relancer</button></div>
        {/if}
      </div>
    {/each}
  </section>
{/if}

<Confirmation
  bind:ouvert={envoiOuvert}
  titre="Envoyer {a?.numero ?? 'la facture'}"
  libelle="Envoyer"
  desactive={rienCoche || (refaire && !f.renvoyer)}
  onconfirmer={envoyer}
>
  {#if a}
    <div class="envoi-dlg">
      <label class="case">
        <input type="checkbox" bind:checked={f.client} disabled={!!a.blocages.length} />
        <span>
          Mail à {a.client}
          <span class="aide">
            {#if a.boite}depuis {a.boite.adresse}, copie dans les envoyés{:else}aucune boîte d’envoi{/if}
          </span>
        </span>
      </label>
      {#each a.blocages as b (b)}<Bandeau ton="attention">{b}</Bandeau>{/each}
      {#if f.client}
        <div class="envoi-champs">
          <Champ libelle="Destinataires" type="textarea" bind:valeur={f.destinataires} aide="Une adresse par ligne" />
          <Champ libelle="Copie" type="textarea" bind:valeur={f.copie} />
          <Champ libelle="Objet" bind:valeur={f.objet} />
          <Champ libelle="Texte" type="textarea" bind:valeur={f.corps} aide={a.pieces_jointes.length
              ? `Pièces jointes : facture + appel (${a.pieces_jointes.join(', ')})`
              : 'Pièces jointes : le PDF Factur-X de la facture'}
          />
        </div>
        {#each a.avertissements as w (w)}<Bandeau ton="attention">{w}</Bandeau>{/each}
      {/if}
      {#if a.depot_vente}
        <label class="case">
          <input type="checkbox" bind:checked={f.depotVente} />
          <span>
            Dépôt en facture de vente chez {a.societe}
            <span class="aide">{a.depot_vente.outil ?? 'Dext/Yooz'} : {a.depot_vente.adresse}</span>
          </span>
        </label>
      {/if}
      {#if a.depot_achat}
        <label class="case">
          <input type="checkbox" bind:checked={f.depotAchat} />
          <span>
            Dépôt en facture d’achat chez {a.depot_achat.societe}
            <span class="aide">{a.depot_achat.outil ?? 'Dext/Yooz'} : {a.depot_achat.adresse}</span>
          </span>
        </label>
      {/if}
      {#if refaire}
        <Bandeau ton="attention">Déjà envoyé par ce canal.</Bandeau>
        <label class="case"><input type="checkbox" bind:checked={f.renvoyer} /> <span>Renvoyer quand même</span></label>
      {/if}
      <div class="envoi-essai">
        <Champ libelle="Essai vers" type="email" bind:valeur={essaiA} aide={a.pieces_jointes.length ? 'Le message part à cette adresse seulement, avec la facture et l’appel' : 'Le message part à cette adresse seulement, avec le PDF'} />
        <button type="button" class="btn sm" disabled={!essaiA.trim() || !a.boite} onclick={essayer}>Envoyer un essai</button>
      </div>
      {#if essaiInfo}<p class="petit" role="status">{essaiInfo}</p>{/if}
      {#if erreurEnvoi}<p class="envoi-erreur" role="alert">{erreurEnvoi}</p>{/if}
    </div>
  {/if}
</Confirmation>

<Confirmation bind:ouvert={relanceOuvert} titre="Relancer cet envoi ?" libelle="Relancer" onconfirmer={relancer}>
  {#if relance}
    <p>Le même message repart ({libelleCanal(relance.canal as never).toLowerCase()}).</p>
    {#if relance.message?.includes('état inconnu')}
      <Bandeau ton="attention">L’envoi précédent a été interrompu : vérifiez qu’il n’est pas déjà arrivé avant de relancer.</Bandeau>
    {/if}
    {#if erreurRelance}<p class="envoi-erreur" role="alert">{erreurRelance}</p>{/if}
  {/if}
</Confirmation>

<Confirmation bind:ouvert={paiementOuvert} titre="Marquer cette facture payée" libelle="Marquer payée" onconfirmer={payer}>
  <div class="envoi-dlg">
    <Champ libelle="Date du paiement" type="date" bind:valeur={datePaiement} requis />
    <Champ libelle="Montant reçu (€)" bind:valeur={montantPaye} inputmode="decimal" aide="Le total TTC par défaut" />
    {#if erreurPaiement}<p class="envoi-erreur" role="alert">{erreurPaiement}</p>{/if}
  </div>
</Confirmation>

<Confirmation bind:ouvert={annulationOuvert} titre="Annuler le paiement ?" libelle="Annuler le paiement" danger onconfirmer={annulerPaiement}>
  La facture redevient envoyée (ou émise si rien n’est parti).
</Confirmation>

<style>
  .envoi-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--e2);
    margin: var(--e3) 0;
  }
  .envoi-paye {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--e2);
    margin: var(--e2) 0;
    font-size: 16px;
  }
  .envoi-vide {
    margin: var(--e2) 0;
  }
  .envoi-message {
    grid-column: 1 / -1;
    word-break: break-word;
  }
  .envoi-message.echec {
    color: var(--err-ink);
  }
  .envoi-dlg {
    display: grid;
    gap: var(--e3);
    margin-top: var(--e3);
    text-align: left;
  }
  .envoi-champs {
    display: grid;
    gap: var(--e3);
    padding-left: var(--e6);
  }
  .envoi-essai {
    display: grid;
    gap: var(--e2);
    padding-top: var(--e3);
    border-top: 1px solid var(--line);
    justify-items: start;
  }
  .envoi-erreur {
    color: var(--err-ink);
    font-size: 15px;
    margin: 0;
  }
</style>
