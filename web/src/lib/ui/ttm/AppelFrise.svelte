<script lang="ts">
  // Cheminement d'un appel TTM : reçu et contrôlé, facturé, envoyé à TTM (même rail que DocFrise,
  // avec ses propres étapes).
  import { etapesAppel } from './ttm.ts';
  import type { FicheAppelTtm } from '#lib/types.ts';

  let { fiche }: { fiche: FicheAppelTtm } = $props();
  const SIGNES = { ok: '✓', alerte: '!', creux: '' } as const;
  const ETATS = { ok: 'fait', alerte: 'à voir', creux: 'pas encore' } as const;
  let etapes = $derived(etapesAppel(fiche));
</script>

<nav class="frise-appel" aria-label="Cheminement de l'appel">
  <ol>
    {#each etapes as e (e.cle)}
      <li class="etape {e.etat}">
        <span class="rond" aria-hidden="true">{SIGNES[e.etat]}</span>
        <div class="corps">
          <b>{e.titre}<span class="sr-seul"> : {ETATS[e.etat]}</span></b>
          <span class="det">{e.detail}</span>
        </div>
      </li>
    {/each}
  </ol>
</nav>

<style>
  .frise-appel ol {
    display: flex;
    gap: 0;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .etape {
    position: relative;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    padding-right: 12px;
  }
  .etape:not(:last-child)::after {
    content: '';
    position: absolute;
    top: 15px;
    left: 38px;
    right: 8px;
    height: 2px;
    background: var(--line);
  }
  .etape.ok:not(:last-child)::after {
    background: var(--accent);
  }
  .rond {
    z-index: 1;
    flex: none;
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    border-radius: 50%;
    border: 2px solid var(--line);
    background: var(--white);
    font-size: 14px;
    font-weight: 600;
    color: var(--muted);
  }
  .ok .rond {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--white);
  }
  .alerte .rond {
    border-color: #b45309;
    color: #b45309;
  }
  .corps {
    display: flex;
    flex-direction: column;
    min-width: 0;
    padding-top: 2px;
    background: transparent;
  }
  .corps b {
    font-size: 15px;
    font-weight: 500;
    color: var(--text);
  }
  .det {
    font-size: 14px;
    color: var(--text2);
    overflow-wrap: anywhere;
  }
  @media (max-width: 760px) {
    .frise-appel ol {
      flex-direction: column;
      gap: 10px;
    }
    .etape {
      flex-direction: row;
      gap: 10px;
    }
    .etape:not(:last-child)::after {
      display: none;
    }
  }
</style>
