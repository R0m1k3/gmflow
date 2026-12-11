<script lang="ts">
  // Tarifs de rachat TTM (prix à la tonne HT par matière et par période) : un appel dont le prix
  // s'écarte du tarif connu reçoit un avertissement à relire.
  import { message } from '#lib/api.ts';
  import { dateSimple } from '#lib/format.ts';
  import type { TarifRachat } from '#lib/types.ts';
  import Bandeau from '../Bandeau.svelte';
  import Champ from '../Champ.svelte';
  import ErreurAction from '../ErreurAction.svelte';
  import Montant from '../Montant.svelte';
  import Vide from '../Vide.svelte';
  import { appelsTtm } from './ttm.ts';

  let tarifs = $state<TarifRachat[]>([]);
  let charge = $state(false);
  let erreur = $state<unknown>(null);
  let echec = $state('');
  let matiere = $state('');
  let prix = $state('');
  let debut = $state('');
  let fin = $state('');

  async function charger() {
    erreur = null;
    try {
      tarifs = await appelsTtm.tarifs();
    } catch (x) {
      erreur = x;
    } finally {
      charge = true;
    }
  }
  $effect(() => {
    void charger();
  });

  async function ajouter(e: Event) {
    e.preventDefault();
    echec = '';
    const p = Number(prix.trim().replace(',', '.'));
    if (!matiere.trim() || !Number.isFinite(p) || p <= 0) {
      echec = 'Indiquez la matière et un prix à la tonne positif.';
      return;
    }
    try {
      tarifs = await appelsTtm.enregistrerTarif({ matiere: matiere.trim(), prix_tonne: p, debut: debut || null, fin: fin || null });
      matiere = prix = debut = fin = '';
    } catch (x) {
      echec = message(x);
    }
  }
  async function retirer(id: number) {
    echec = '';
    try {
      tarifs = await appelsTtm.supprimerTarif(id);
    } catch (x) {
      echec = message(x);
    }
  }
</script>

<div class="tarifs">
  <h2>Tarifs de rachat</h2>
  <p class="muted">
    Le prix à la tonne HT que TTM applique, par matière. Sans « début », le tarif vaut depuis le 1er janvier 2000 ; sans « fin », il
    court toujours.
  </p>
  {#if erreur}
    <ErreurAction {erreur} titre="Tarifs non chargés." onreessayer={charger} />
  {:else if charge && !tarifs.length}
    <Vide titre="Aucun tarif" texte="Les appels ne sont alors comparés à rien : ajoutez un tarif pour être prévenu d'un écart." compact />
  {:else if tarifs.length}
    <div class="defile">
      <table>
        <thead><tr><th>Matière</th><th class="d">Prix / T HT</th><th>Depuis</th><th>Jusqu'au</th><th></th></tr></thead>
        <tbody>
          {#each tarifs as t (t.id)}
            <tr>
              <td>{t.matiere}</td>
              <td class="d"><Montant valeur={t.prix_tonne} /></td>
              <td class="num">{dateSimple(t.debut)}</td>
              <td class="num">{t.fin ? dateSimple(t.fin) : 'sans fin'}</td>
              <td class="d"><button type="button" class="btn" onclick={() => retirer(t.id)}>Retirer</button></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
  <form onsubmit={ajouter}>
    <h3>Ajouter ou changer un tarif</h3>
    <div class="grille">
      <Champ libelle="Matière" bind:valeur={matiere} placeholder="CARTON" requis />
      <Champ libelle="Prix à la tonne HT" bind:valeur={prix} inputmode="decimal" requis />
      <Champ libelle="Depuis le" type="date" bind:valeur={debut} />
      <Champ libelle="Jusqu'au" type="date" bind:valeur={fin} />
    </div>
    {#if echec}<Bandeau ton="erreur">{echec}</Bandeau>{/if}
    <button type="submit" class="btn principal">Enregistrer le tarif</button>
  </form>
</div>

<style>
  .tarifs {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    max-width: 880px;
  }
  h2 {
    font-size: 22px;
    font-weight: 500;
  }
  h3 {
    font-size: 18px;
    font-weight: 500;
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--e3);
    align-items: flex-start;
  }
  .grille {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: var(--e3);
    align-self: stretch;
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
  .d {
    text-align: right;
    white-space: nowrap;
  }
</style>
