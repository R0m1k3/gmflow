<script lang="ts">
  // Solde mensuel collecte / rachat avec TTM, par société : ce que TTM nous facture (collecte)
  // moins ce que nous lui facturons (rachat). Positif : TTM nous doit.
  import { nomCourtSociete } from '#lib/libelles.ts';
  import { societe } from '#lib/societe.svelte.ts';
  import type { SoldeTtmMois } from '#lib/types.ts';
  import Chargement from '../Chargement.svelte';
  import ErreurAction from '../ErreurAction.svelte';
  import Montant from '../Montant.svelte';
  import Vide from '../Vide.svelte';
  import { appelsTtm } from './ttm.ts';

  let { onappels }: { onappels: (mois: string) => void } = $props();

  const anneeCourante = Number(
    new Intl.DateTimeFormat('en-GB', { timeZone: 'Europe/Paris', year: 'numeric' }).format(new Date())
  );
  let annee = $state(anneeCourante);
  let lignes = $state<SoldeTtmMois[]>([]);
  let charge = $state(false);
  let erreur = $state<unknown>(null);

  async function charger() {
    erreur = null;
    charge = false;
    try {
      lignes = await appelsTtm.solde(annee);
    } catch (x) {
      erreur = x;
    } finally {
      charge = true;
    }
  }
  $effect(() => {
    void annee;
    void charger();
  });

  const fmtMois = new Intl.DateTimeFormat('fr-FR', { month: 'long', year: 'numeric', timeZone: 'UTC' });
  const libelleMois = (m: string) => {
    const t = fmtMois.format(new Date(`${m}-01T12:00:00Z`));
    return t.charAt(0).toUpperCase() + t.slice(1);
  };
  /** Seulement la société choisie en haut (toutes si aucune). */
  let visibles = $derived(societe.id === null ? lignes : lignes.filter((l) => l.societe_id === societe.id));
  let total = $derived(visibles.reduce((s, l) => s + l.solde_ht, 0));
</script>

<div class="solde">
  <div class="tete">
    <h2>Solde collecte / rachat {annee}</h2>
    <div class="annee" role="group" aria-label="Année">
      <button type="button" class="btn" onclick={() => (annee -= 1)}>{annee - 1}</button>
      <button type="button" class="btn" disabled={annee >= anneeCourante} onclick={() => (annee += 1)}>{annee + 1}</button>
    </div>
  </div>
  <p class="muted">
    Collecte : factures de TTM moins avoirs (HT). Rachat : nos factures de rachat moins avoirs, plus les appels déclarés « déjà
    facturés ». Solde positif : TTM nous doit.
  </p>
  {#if erreur}
    <ErreurAction {erreur} titre="Solde non chargé." onreessayer={charger} />
  {:else if !charge}
    <Chargement />
  {:else if !visibles.length}
    <Vide titre="Rien sur {annee}" texte="Aucune facture de TTM reçue ni aucun appel facturé cette année-là." compact />
  {:else}
    <div class="defile">
      <table>
        <thead>
          <tr>
            <th>Mois</th><th>Société</th><th class="d">Collecte HT</th><th class="d">Rachat HT</th><th class="d">Solde</th>
            <th class="d">Appels à facturer</th>
          </tr>
        </thead>
        <tbody>
          {#each visibles as l (l.mois + l.societe_id)}
            <tr>
              <td>{libelleMois(l.mois)}</td>
              <td>{nomCourtSociete(l.societe)}</td>
              <td class="d"><Montant valeur={l.collecte_ht} /></td>
              <td class="d"><Montant valeur={l.rachat_ht} /></td>
              <td class="d fort"><Montant valeur={l.solde_ht} /></td>
              <td class="d">
                {#if l.appels_a_facturer}
                  <button type="button" class="lien" onclick={() => onappels(l.mois)}>{l.appels_a_facturer} à traiter</button>
                {:else}
                  <span class="muted">—</span>
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
        <tfoot>
          <tr><th colspan="4" scope="row">Solde de l'année (toutes sociétés)</th><td class="d fort"><Montant valeur={total} /></td><td></td></tr>
        </tfoot>
      </table>
    </div>
  {/if}
</div>

<style>
  .solde {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    max-width: 1120px;
  }
  .tete {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--e3);
  }
  h2 {
    font-size: 22px;
    font-weight: 500;
  }
  .annee {
    display: flex;
    gap: var(--e2);
  }
  .defile {
    overflow-x: auto;
    border-radius: var(--r3);
    box-shadow: 0 0 0 1px var(--line);
    background: var(--white);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 15px;
  }
  th,
  td {
    padding: 10px 14px;
    text-align: left;
    font-weight: 400;
    border-bottom: 1px solid var(--line);
  }
  thead th {
    font-size: 14px;
    color: var(--muted);
  }
  tfoot th {
    text-align: right;
    font-weight: 500;
  }
  .d {
    text-align: right;
    white-space: nowrap;
  }
  .fort {
    font-weight: 500;
  }
  .lien {
    border: 0;
    background: none;
    padding: 0;
    font-size: 15px;
    color: var(--accent);
    text-decoration: underline;
    cursor: pointer;
  }
</style>
