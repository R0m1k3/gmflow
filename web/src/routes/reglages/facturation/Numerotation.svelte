<script lang="ts">
  // Onglet « Numérotation » : préfixes, dernier numéro de l'année (reprise de Dolibarr), prochain numéro.
  import { api, message } from '#lib/api.ts';
  import { entreeDe, formatNumero } from '#lib/facturation.ts';
  import type { SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Champ from '#lib/ui/Champ.svelte';

  let { societe, onchange }: { societe: SocieteEmettrice; onchange: () => Promise<void> } = $props();

  const annee = new Date().getFullYear();
  const jour = () => {
    const d = new Date();
    return `${annee}-${String(d.getMonth() + 1).padStart(2, '0')}-01`;
  };
  const initial = () => ({
    dernier: String(societe.compteurs.find((c) => c.annee === annee)?.dernier ?? ''),
    facture: societe.prefixe_facture,
    avoir: societe.prefixe_avoir
  });
  const depart = initial();
  let dernier = $state(depart.dernier);
  let prefFacture = $state(depart.facture);
  let prefAvoir = $state(depart.avoir);
  let erreur = $state('');
  let info = $state('');
  let enCours = $state(false);

  let n = $derived(dernier.trim() === '' ? NaN : Number(dernier));
  let prochain = $derived(Number.isInteger(n) && n >= 0 ? formatNumero(prefFacture || 'FA', jour(), n + 1) : null);
  let autres = $derived(societe.compteurs.filter((c) => c.annee !== annee));

  async function enregistrer(e: SubmitEvent) {
    e.preventDefault();
    erreur = info = '';
    if (!Number.isInteger(n) || n < 0) {
      erreur = 'Dernier numéro : un entier est attendu (0 si aucune facture cette année).';
      return;
    }
    enCours = true;
    try {
      await api.put(`/api/facturation/societes/${societe.id}`, entreeDe(societe, { prefixe_facture: prefFacture, prefixe_avoir: prefAvoir }));
      await api.put(`/api/facturation/societes/${societe.id}/compteur`, { annee, dernier: n });
      await onchange();
      info = 'Numérotation enregistrée.';
    } catch (x) {
      erreur = message(x);
    } finally {
      enCours = false;
    }
  }
</script>

<form onsubmit={enregistrer} class="fn-form">
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}
  <div class="fn-prefixes">
    <Champ libelle="Préfixe des factures" bind:valeur={prefFacture} mono aide="1 à 4 lettres." />
    <Champ libelle="Préfixe des avoirs" bind:valeur={prefAvoir} mono aide="Même compteur que les factures." />
  </div>
  <div class="fn-compteur">
    <Champ libelle="Dernier numéro attribué en {annee} (reprise de Dolibarr)" bind:valeur={dernier} inputmode="numeric" mono />
    <p class="fn-prochain">
      {#if prochain}La prochaine facture sera <b class="num">{prochain}</b>{:else}Sans dernier numéro, aucune facture ne peut être émise.{/if}
    </p>
  </div>
  {#if autres.length}<p class="t2">Autres années : {autres.map((c) => `${c.annee} : ${c.dernier}`).join(' · ')}</p>{/if}
  <div class="fn-pied"><button class="btn principal" class:en-cours={enCours} disabled={enCours}>Enregistrer</button></div>
</form>

<style>
  .fn-form {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
  }
  .fn-form p {
    margin: 0;
  }
  .fn-prefixes {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--e4) var(--e5);
  }
  .fn-compteur {
    display: flex;
    flex-direction: column;
    gap: var(--e2);
    padding: var(--e4);
    border-radius: var(--r3);
    background: var(--pane);
    max-width: 420px;
  }
  .fn-prochain {
    color: var(--text2);
  }
</style>
