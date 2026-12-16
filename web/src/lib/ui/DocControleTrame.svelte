<script lang="ts">
  import type { ControleTrame } from '#lib/types.ts';
  import { ecartsDe, ligneControle } from './DocControleTrame.ts';
  // Contrôle de la trame BO Phénix : ligne d'état, écarts (valeur de la trame en face de celle imprimée
  // sur la pièce) et « Vérifier de nouveau ». Rendu dans le bloc Export Phénix.
  import Etiquette from './Etiquette.svelte';

  let { controle, demande = false, onverifier }: { controle: ControleTrame; demande?: boolean; onverifier: () => void } = $props();

  let ligne = $derived(ligneControle(controle));
  let ecarts = $derived(ecartsDe(controle));
  let enCours = $derived(controle.claude.etat === 'en_attente' || controle.claude.etat === 'en_cours');
  let note = $derived(controle.arithmetique.note);
</script>

{#if controle.claude.etat !== 'non_applicable' || ligne || note}
  <div class="controle">
    <p class="ligne">
      {#if ligne}<Etiquette ton={ligne.ton}>{ligne.texte}</Etiquette>{/if}
      {#if note}<span class="note">{note}</span>{/if}
      {#if controle.claude.etat !== 'non_applicable'}
        <button type="button" class="btn-lien" onclick={onverifier} disabled={demande || enCours}>Vérifier de nouveau</button>
      {/if}
    </p>
    {#if ecarts.length}
      <details class="ecarts">
        <summary>{ecarts.length} écart{ecarts.length > 1 ? 's' : ''} à regarder</summary>
        <ul>
          {#each ecarts as e, i (i)}
            <li class:grave={e.gravite === 'grave'}>
              <span class="quelle">{e.rangee !== null ? `Rangée ${e.rangee}` : 'Trame'}{e.article ? `, ${e.article}` : ''}{e.colonne ? ` · ${e.colonne}` : ''}</span>
              {#if e.valeur_trame !== null || e.valeur_imprimee !== null}
                <span class="valeurs">trame <b>{e.valeur_trame ?? '—'}</b> · pièce <b>{e.valeur_imprimee ?? '—'}</b></span>
              {/if}
              <span class="msg">{e.message}</span>
            </li>
          {/each}
        </ul>
      </details>
    {/if}
  </div>
{/if}

<style>
  .controle {
    margin-top: var(--e3);
  }
  .ligne {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px var(--e2);
    margin: 0;
    font-size: 14px;
    color: var(--text2);
  }
  .ligne .btn-lien {
    margin-left: auto;
  }
  .ecarts {
    margin-top: var(--e2);
    font-size: 15px;
    color: var(--text2);
  }
  .ecarts summary {
    cursor: pointer;
    font-weight: 500;
    color: var(--text);
  }
  .ecarts ul {
    margin: var(--e2) 0 0;
    padding-left: 18px;
  }
  .ecarts li {
    margin-bottom: var(--e2);
  }
  .ecarts li > span {
    display: block;
  }
  .quelle {
    color: var(--text);
    font-weight: 500;
  }
  .grave .quelle {
    color: var(--erreur, var(--text));
  }
  .valeurs {
    font-size: 14px;
  }
</style>
