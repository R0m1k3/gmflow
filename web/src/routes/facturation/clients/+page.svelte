<script lang="ts">
  // Clients facturés (Facturation, admins seulement) : les tiers à qui GMFlow émet des factures
  // (une de nos sociétés, TTM…). Liste à filets, ajout et modification en place.
  import { page } from '$app/state';
  import { tick } from 'svelte';
  import { api, message } from '#lib/api.ts';
  import { VARIABLES } from '#lib/facturationEnvoi.ts';
  import { session } from '#lib/session.svelte.ts';
  import type { ClientFacture, EntreeClientFacture, SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Champ from '#lib/ui/Champ.svelte';
  import Chargement from '#lib/ui/Chargement.svelte';
  import ClientEnvoi from '#lib/ui/ClientEnvoi.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import Icone from '#lib/ui/Icone.svelte';
  import RefusAdmin from '#lib/ui/RefusAdmin.svelte';
  import Vide from '#lib/ui/Vide.svelte';

  type Form = {
    id: number | null;
    raison_sociale: string;
    adresse: string;
    siret: string;
    tva: string;
    code_client: string;
    courriels: string;
    copie: string;
    societe_id: string;
    archive: boolean;
    modele_objet: string;
    modele_corps: string;
    /** Champs que cet écran ne montre pas (lots suivants) : renvoyés tels quels. */
    reste: Pick<EntreeClientFacture, 'fournisseur_id'>;
  };
  const vide = (): Form => ({
    id: null,
    raison_sociale: '',
    adresse: '',
    siret: '',
    tva: '',
    code_client: '',
    courriels: '',
    copie: '',
    societe_id: '',
    archive: false,
    modele_objet: '',
    modele_corps: '',
    reste: {}
  });

  let admin = $derived(session.moi?.role === 'admin');
  let clients = $state<ClientFacture[]>([]);
  let societes = $state<SocieteEmettrice[]>([]);
  let charge = $state(false);
  let f = $state<Form | null>(null);
  let erreur = $state('');
  let info = $state('');
  let enCours = $state(false);

  async function lire() {
    try {
      [clients, societes] = await Promise.all([api.get<ClientFacture[]>('/api/facturation/clients'), api.get<SocieteEmettrice[]>('/api/facturation/societes')]);
    } catch (e) {
      erreur = message(e);
    }
    charge = true;
  }
  $effect(() => {
    if (admin) void lire();
  });
  $effect(() => {
    if (charge && page.url.searchParams.get('nouveau') === '1' && !f) nouveau();
  });

  const lignes = (s: string) => s.split('\n').map((x) => x.trim()).filter(Boolean);
  async function focaliser() {
    await tick();
    document.querySelector<HTMLInputElement>('#clients-facture form input')?.focus({ preventScroll: true });
  }
  function nouveau() {
    erreur = info = '';
    f = vide();
    void focaliser();
  }
  function modifier(c: ClientFacture) {
    erreur = info = '';
    f = {
      id: c.id,
      raison_sociale: c.raison_sociale,
      adresse: c.adresse,
      siret: c.siret ?? '',
      tva: c.tva ?? '',
      code_client: c.code_client ?? '',
      courriels: c.courriels.join('\n'),
      copie: c.copie.join('\n'),
      societe_id: c.societe_id ? String(c.societe_id) : '',
      archive: c.archive,
      modele_objet: c.modele_objet ?? '',
      modele_corps: c.modele_corps ?? '',
      reste: { fournisseur_id: c.fournisseur_id }
    };
    void focaliser();
  }
  async function enregistrer(e: SubmitEvent) {
    e.preventDefault();
    if (!f) return;
    erreur = '';
    enCours = true;
    const corps: EntreeClientFacture = {
      raison_sociale: f.raison_sociale,
      adresse: f.adresse,
      siret: f.siret || null,
      tva: f.tva || null,
      code_client: f.code_client || null,
      courriels: lignes(f.courriels),
      copie: lignes(f.copie),
      societe_id: f.societe_id ? Number(f.societe_id) : null,
      archive: f.archive,
      modele_objet: f.modele_objet.trim() || null,
      modele_corps: f.modele_corps.trim() || null,
      ...f.reste
    };
    try {
      if (f.id === null) await api.post('/api/facturation/clients', corps);
      else await api.put(`/api/facturation/clients/${f.id}`, corps);
      info = f.id === null ? 'Client ajouté.' : 'Client enregistré.';
      f = null;
      await lire();
    } catch (x) {
      erreur = message(x);
    } finally {
      enCours = false;
    }
  }
  const nomSociete = (id: number | null) => societes.find((s) => s.id === id)?.raison_sociale;
</script>

<svelte:head><title>Clients · Facturation · GMFlow</title></svelte:head>

{#if session.moi && !admin}
  <div class="page"><RefusAdmin /></div>
{:else}
  <div class="page etroite">
    <div class="page-h">
      <h1>Clients</h1>
      <span class="sp"></span>
      {#if !f}<button type="button" class="btn sm" onclick={nouveau}><Icone nom="plus" />Ajouter un client</button>{/if}
    </div>
    <p class="t2">Les tiers à qui GMFlow émet des factures. Le client peut être l’une de vos sociétés.</p>
    {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}
    {#if !charge}
      <Chargement texte="Chargement" />
    {:else}
      <div class="liste-clients" id="clients-facture">
        {#if f}
          <form onsubmit={enregistrer} class="fc-form">
            <h3>{f.id ? `Modifier ${f.raison_sociale || 'le client'}` : 'Nouveau client'}</h3>
            {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
            <div class="formulaire">
              <div class="plein"><Champ libelle="Raison sociale" bind:valeur={f.raison_sociale} requis /></div>
              <div class="plein"><Champ libelle="Adresse" type="textarea" bind:valeur={f.adresse} aide="Imprimée sur la facture, une ligne par rang d’adresse." /></div>
              <Champ libelle="SIRET" bind:valeur={f.siret} mono inputmode="numeric" />
              <Champ libelle="N° de TVA" bind:valeur={f.tva} mono />
              <Champ libelle="Code client" bind:valeur={f.code_client} mono placeholder="CU2412-00001" />
              <Champ libelle="Société de GMFlow" type="select" bind:valeur={f.societe_id} options={[{ valeur: '', libelle: 'Aucune (client extérieur)' }, ...societes.filter((s) => !s.archivee).map((s) => ({ valeur: String(s.id), libelle: s.raison_sociale }))]} />
              <Champ libelle="Adresses d’envoi" type="textarea" bind:valeur={f.courriels} aide="Une adresse par ligne : où partira la facture." />
              <Champ libelle="Copie" type="textarea" bind:valeur={f.copie} aide="Une adresse par ligne." />
              <div class="plein"><Champ libelle="Objet du mail" bind:valeur={f.modele_objet} placeholder="Facture {'{numero}'} - {'{societe}'}" aide="Vide : le modèle par défaut." /></div>
              <div class="plein"><Champ libelle="Texte du mail" type="textarea" bind:valeur={f.modele_corps} aide="Vide : le modèle par défaut." /></div>
              <div class="plein variables-mail">
                <span class="petit t2">Variables :</span>
                {#each VARIABLES as v (v.nom)}<code title={v.sens}>{'{' + v.nom + '}'}</code>{/each}
              </div>
              {#if f.id}
                <label class="case plein"><input type="checkbox" bind:checked={f.archive} /><span>Archivé<span class="aide">Il n’est plus proposé pour une nouvelle facture ; ses factures restent.</span></span></label>
              {/if}
            </div>
            <div class="form-f">
              <button class="btn principal" class:en-cours={enCours} disabled={enCours}>{f.id ? 'Enregistrer' : 'Ajouter le client'}</button>
              <button type="button" class="btn fantome" onclick={() => (f = null)}>Annuler</button>
            </div>
          </form>
          {#if f.id}
            {@const enreg = clients.find((c) => c.id === f?.id)}
            {#if enreg}<ClientEnvoi client={enreg} />{/if}
          {/if}
        {/if}
        {#if !clients.length && !f}
          <Vide compact icone="batiment" titre="Aucun client" texte="Ajoutez le premier pour pouvoir facturer.">
            <button type="button" class="btn sm" onclick={nouveau}>Ajouter un client</button>
          </Vide>
        {/if}
        {#each clients as c (c.id)}
          {#if !(f && f.id === c.id)}
            <div class="fc-rang" class:archive={c.archive}>
              <div class="g">
                <span class="t">{c.raison_sociale}
                  {#if c.societe_id}<Etiquette ton="info">Société de GMFlow</Etiquette>{/if}
                  {#if c.archive}<Etiquette ton="pale">Archivé</Etiquette>{/if}
                </span>
                <span class="s">
                  {c.adresse.split('\n').filter(Boolean).join(', ') || 'Adresse à compléter'}{#if c.tva}{' '}· TVA <span class="num">{c.tva}</span>{/if}{#if c.code_client}{' '}· <span class="num">{c.code_client}</span>{/if}
                </span>
                <span class="s">{#if c.courriels.length}Envoi : {c.courriels.join(', ')}{:else}Pas d’adresse d’envoi{/if}{#if c.societe_id}{' '}· {nomSociete(c.societe_id)}{/if}</span>
              </div>
              <button type="button" class="lien-a" onclick={() => modifier(c)}>Modifier</button>
            </div>
          {/if}
        {/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .variables-mail {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--e2);
  }
  .variables-mail code {
    padding: 2px 6px;
    border-radius: var(--r1);
    background: var(--sunk);
    font-size: 14px;
  }
  .liste-clients {
    display: flex;
    flex-direction: column;
    margin-top: var(--e4);
  }
  .fc-rang {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--e4);
    padding: var(--e4) 0;
    border-bottom: 1px solid var(--line-faint);
  }
  .fc-rang .g {
    display: flex;
    flex-direction: column;
    gap: var(--e1);
    min-width: 0;
  }
  .fc-rang .t {
    font-size: 17px;
    font-weight: 650;
  }
  .fc-rang .t :global(.etiquette) {
    margin-left: var(--e2);
  }
  .fc-rang .s {
    color: var(--text2);
    font-size: 15px;
  }
  .fc-rang.archive .t {
    color: var(--text2);
  }
  .fc-form {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    padding: var(--e5);
    margin-bottom: var(--e4);
    border: 1px solid var(--line);
    border-radius: var(--r3);
    background: var(--white);
  }
  .fc-form h3 {
    margin: 0;
    font-size: 19px;
    font-weight: 600;
  }
  .form-f {
    display: flex;
    gap: var(--e3);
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
