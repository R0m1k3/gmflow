<script lang="ts">
  // Prix HT des palettes rachetées par BMB (Réglages > Facturation) : un prix par type de palette.
  import { api, message } from '#lib/api.ts';
  import type { EcranPalettes, TarifsPalettes } from '#lib/types.ts';
  import Bandeau from './Bandeau.svelte';
  import Champ from './Champ.svelte';
  import { ecrirePrix, lirePrix } from './palettesOutils.ts';

  let europe = $state('');
  let perdue = $state('');
  let charge = $state(false);
  let enCours = $state(false);
  let erreur = $state('');
  let fait = $state(false);

  function montrer(t: TarifsPalettes) {
    europe = ecrirePrix(t.europe);
    perdue = ecrirePrix(t.perdue);
  }
  $effect(() => {
    api
      .get<EcranPalettes>('/api/facturation/palettes')
      .then((e) => {
        montrer(e.tarifs);
        charge = true;
      })
      .catch((x) => (erreur = message(x)));
  });

  async function enregistrer(e: Event) {
    e.preventDefault();
    erreur = '';
    fait = false;
    const corps = { europe: lirePrix(europe), perdue: lirePrix(perdue) };
    if (corps.europe === null || corps.perdue === null) {
      erreur = 'Indiquez les deux prix HT, en euros par palette.';
      return;
    }
    enCours = true;
    try {
      montrer(await api.put<TarifsPalettes>('/api/facturation/palettes/tarifs', corps));
      fait = true;
    } catch (x) {
      erreur = message(x);
    } finally {
      enCours = false;
    }
  }
</script>

<form onsubmit={enregistrer}>
  <div class="grille">
    <Champ libelle="Palette Europe, prix HT" bind:valeur={europe} inputmode="decimal" desactive={!charge} requis />
    <Champ libelle="Palette perdue, prix HT" bind:valeur={perdue} inputmode="decimal" desactive={!charge} requis />
  </div>
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if fait}<Bandeau ton="ok" role="status">Prix enregistrés.</Bandeau>{/if}
  <button type="submit" class="btn principal" disabled={!charge || enCours}>Enregistrer les prix</button>
</form>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: var(--e3);
    align-items: flex-start;
    max-width: 560px;
  }
  .grille {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: var(--e3);
    align-self: stretch;
  }
</style>
