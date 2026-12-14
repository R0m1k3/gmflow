<script lang="ts">
  // « Émettre et envoyer » : l'enchaînement d'une facture en brouillon, en une seule confirmation.
  // Le dialogue dit d'abord ce qui va se passer (numéro définitif, mail, dépôts), puis émet et
  // demande l'envoi par les canaux que « Envoyer » coche par défaut, avec le message du modèle du
  // client. Pour modifier le mail ou les dépôts : la fiche de la facture (Émettre, puis Envoyer).
  //   <EmettreEnvoyer bind:this={chaine} onfait={(r) => …} />   puis   chaine.ouvrir(factureId)
  // Rien ne part sans la confirmation de ce dialogue.
  import { api, message } from '#lib/api.ts';
  import { demandeEnvoi, planEnvoi, recapitulatif, rienAEnvoyer, type ResultatEnchainement } from '#lib/enchainement.ts';
  import { prochainNumero } from '#lib/facturation.ts';
  import type { ApercuEnvoiFacture, FicheFactureEmise, SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from './Bandeau.svelte';
  import Chargement from './Chargement.svelte';
  import Confirmation from './Confirmation.svelte';

  let { onfait }: { onfait?: (r: ResultatEnchainement) => void | Promise<void> } = $props();

  let ouvert = $state(false);
  let factureId = $state<number | null>(null);
  let fiche = $state<FicheFactureEmise | null>(null);
  let apercu = $state<ApercuEnvoiFacture | null>(null);
  let numero = $state<string | null>(null);
  let erreur = $state('');

  export async function ouvrir(id: number) {
    factureId = id;
    fiche = null;
    apercu = null;
    numero = null;
    erreur = '';
    ouvert = true;
    try {
      const [f, a, societes] = await Promise.all([
        api.get<FicheFactureEmise>(`/api/facturation/factures/${id}`),
        api.get<ApercuEnvoiFacture>(`/api/facturation/factures/${id}/envoi`),
        api.get<SocieteEmettrice[]>('/api/facturation/societes')
      ]);
      if (factureId !== id) return;
      if (f.statut !== 'brouillon') {
        erreur = `Cette facture est déjà émise (${f.numero ?? 'sans numéro'}) : ouvrez-la pour l’envoyer.`;
        return;
      }
      const s = societes.find((x) => x.id === f.societe_id);
      numero = s ? prochainNumero(s, f.date_facture, f.type) : null;
      if (!numero) erreur = `Le dernier numéro de ${f.societe} n’est pas réglé pour ${f.date_facture.slice(0, 4)} : Réglages > Facturation.`;
      fiche = f;
      apercu = a;
    } catch (e) {
      erreur = message(e);
    }
  }

  let plan = $derived(apercu ? planEnvoi(apercu) : null);
  let seulementEmettre = $derived(plan ? rienAEnvoyer(plan) : false);
  let pret = $derived(!!fiche && !!apercu && !!numero);

  async function confirmer() {
    if (!fiche || factureId === null) return;
    const id = factureId;
    erreur = '';
    let emise: FicheFactureEmise;
    try {
      emise = await api.post<FicheFactureEmise>(`/api/facturation/factures/${id}/emettre`);
    } catch (e) {
      erreur = message(e);
      throw e;
    }
    // La facture a son numéro : quoi qu'il arrive à l'envoi, on le dit et on rend la main.
    let texte = `Facture ${emise.numero} émise.`;
    let envoiDemande = true;
    try {
      const p = planEnvoi(await api.get<ApercuEnvoiFacture>(`/api/facturation/factures/${id}/envoi`));
      if (rienAEnvoyer(p)) {
        texte = `Facture ${emise.numero} émise. Rien n’est parti : aucun envoi n’est réglé pour elle.`;
        envoiDemande = false;
      } else {
        await api.post(`/api/facturation/factures/${id}/envoi`, demandeEnvoi(p));
        texte = `Facture ${emise.numero} émise, envoi demandé : le résultat s’affiche sur la facture.`;
      }
    } catch (e) {
      texte = `Facture ${emise.numero} émise, mais l’envoi n’est pas parti (${message(e)}). Ouvrez la facture pour l’envoyer.`;
      envoiDemande = false;
    }
    await onfait?.({ factureId: id, numero: emise.numero, texte, envoiDemande });
  }
</script>

<Confirmation
  bind:ouvert
  titre={fiche ? `${seulementEmettre ? 'Émettre' : 'Émettre et envoyer'} la facture de ${fiche.client} ?` : 'Émettre et envoyer'}
  libelle={seulementEmettre ? 'Émettre' : 'Émettre et envoyer'}
  desactive={!pret}
  onconfirmer={confirmer}
>
  <div class="chaine">
    {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
    {#if !fiche && !erreur}
      <Chargement texte="Préparation" />
    {:else if fiche && apercu && numero}
      <ul>
        {#each recapitulatif(apercu, numero) as l (l)}<li>{l}</li>{/each}
      </ul>
      {#each apercu.blocages as b (b)}<Bandeau ton="attention" titre="Le mail ne partira pas">{b}</Bandeau>{/each}
      {#if plan?.client}{#each apercu.avertissements as w (w)}<Bandeau ton="attention">{w}</Bandeau>{/each}{/if}
      {#if seulementEmettre}<p class="t2">Aucun envoi n’est réglé pour cette facture : elle sera seulement émise.</p>{/if}
      <p class="petit">
        <a href="/facturation/factures?id={fiche.id}" onclick={() => (ouvert = false)}>Ouvrir la facture pour modifier le mail ou les dépôts</a>
      </p>
    {/if}
  </div>
</Confirmation>

<style>
  .chaine {
    display: flex;
    flex-direction: column;
    gap: var(--e3);
  }
  ul {
    margin: 0;
    padding-left: var(--e5);
    display: flex;
    flex-direction: column;
    gap: var(--e2);
  }
</style>
