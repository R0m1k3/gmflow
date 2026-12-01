<script lang="ts">
  // Frise du cheminement, en haut de la pièce ouverte (au-dessus de la fiche et de l'aperçu) :
  // BL → Logiflow → Facture → Dext / Yooz, la même sur un BL et sur sa facture ; la case de la
  // pièce affichée est encadrée « ici ». Clic sur une case : la fiche montre son détail
  // (`onetape`) ; clic sur un n° souligné : la pièce s'ouvre sur sa page. Calcul : frise.ts.
  import type { CleEtape, EtapeFrise } from './frise.ts';

  let {
    etapes,
    onetape,
    onphenix
  }: {
    etapes: EtapeFrise[];
    onetape: (cle: CleEtape) => void;
    onphenix: () => void;
  } = $props();

  /** Pièces montrées par case ; au-delà, « +N ». */
  const MAX = 2;
  const ETATS = { ok: 'fait', alerte: 'à voir', creux: 'pas encore' } as const;

  // Téléphone (frise qui défile de côté) : la case « ici » est amenée en vue.
  let nav = $state<HTMLElement>();
  $effect(() => {
    const ici = etapes.findIndex((e) => e.ici);
    if (!nav || ici < 0 || nav.scrollWidth <= nav.clientWidth) return;
    const el = nav.querySelector<HTMLElement>('.etape.ici');
    if (el) nav.scrollLeft = el.offsetLeft - (nav.clientWidth - el.offsetWidth) / 2;
  });
</script>

<nav class="frise" aria-label="Cheminement de la pièce" bind:this={nav}>
  <ol>
    {#each etapes as e, i (e.cle)}
      {#if i > 0}<li class="fleche" aria-hidden="true"><svg viewBox="0 0 16 16" width="16" height="16"><path d="M3 8h9M8.5 4l4 4-4 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" /></svg></li>{/if}
      <li class="etape {e.etat}" class:ici={e.ici} data-etape={e.cle} aria-current={e.ici ? 'step' : undefined} title={[e.titre, ...e.pieces.map((p) => p.libelle), ...e.lignes, ...e.etiquettes.map((t) => t.texte)].join('\n')}>
        <div class="tete">
          <span class="pt {e.etat}" aria-hidden="true"></span>
          <button type="button" class="titre" onclick={() => onetape(e.cle)} title="Voir le détail dans la fiche">
            {e.titre}<span class="sr-seul"> : {ETATS[e.etat]}</span>
          </button>
          {#if e.ici}<span class="ici-m">ici</span>{/if}
        </div>
        {#if e.pieces.length}
          <div class="pieces">
            {#each e.pieces.slice(0, MAX) as p (p.id)}
              {#if p.href}<a href={p.href} class="num">{p.libelle}</a>{:else}<b class="num">{p.libelle}</b>{/if}
            {/each}
            {#if e.pieces.length > MAX}<span class="plus">+{e.pieces.length - MAX}</span>{/if}
          </div>
        {/if}
        {#each e.lignes as l, j (j)}<div class="l" class:l1={j === 0} class:l2={j > 0}>{l}</div>{/each}
        {#if e.etiquettes.length}
          <div class="etiqs">
            {#each e.etiquettes as t, j (j)}
              {#if t.action === 'phenix'}
                <button type="button" class="etiq {t.ton}" onclick={onphenix}>{t.texte}</button>
              {:else}
                <span class="etiq {t.ton}">{t.texte}</span>
              {/if}
            {/each}
          </div>
        {/if}
      </li>
    {/each}
  </ol>
</nav>

<style>
  .frise {
    flex: none;
    position: relative;
    container: frise / inline-size;
    padding: 10px var(--e4);
    border-bottom: 1px solid var(--line);
    background: var(--pane);
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    align-items: stretch;
    gap: 6px;
  }
  .fleche {
    flex: none;
    align-self: center;
    color: var(--muted);
    display: grid;
  }
  .etape {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
    padding: 8px 12px 9px;
    border: 1px solid var(--line);
    border-radius: var(--r3);
    background: var(--white);
    font-size: 14px;
    line-height: 1.35;
    color: var(--text2);
  }
  .etape:hover {
    border-color: var(--line2);
  }
  .etape.ici {
    border: 2px solid var(--accent);
    padding: 7px 11px 8px;
    background: var(--accent-clair);
  }
  .tete {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }
  .pt {
    flex: none;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    box-sizing: border-box;
  }
  .pt.ok {
    background: var(--accent);
  }
  .pt.alerte {
    background: var(--warn-line);
  }
  .pt.creux {
    background: var(--white);
    border: 2px solid var(--muted);
  }
  /* toute la case réagit au clic du titre ; les liens et étiquettes passent devant */
  .titre {
    border: 0;
    background: none;
    padding: 0;
    font: inherit;
    font-size: 15px;
    font-weight: 600;
    color: var(--text);
    cursor: pointer;
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .titre::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: inherit;
  }
  .titre:focus-visible {
    outline: none;
  }
  .titre:focus-visible::after {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .ici-m {
    margin-left: auto;
    flex: none;
    font-size: 12px;
    font-weight: 600;
    color: var(--white);
    background: var(--accent);
    border-radius: var(--r-etiq);
    padding: 0 7px;
  }
  .pieces {
    display: flex;
    flex-wrap: wrap;
    gap: 0 8px;
    margin-top: 3px;
    font-size: 15px;
  }
  .pieces a,
  .pieces b,
  .etiq {
    position: relative;
    z-index: 1;
  }
  .pieces a {
    color: var(--accent-ink);
    font-weight: 600;
  }
  .pieces b {
    color: var(--text);
    font-weight: 600;
  }
  .plus {
    color: var(--text2);
  }
  .l {
    margin-top: 2px;
    overflow-wrap: anywhere;
  }
  .etape.alerte .l1 {
    color: var(--warn-ink);
  }
  .etiqs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin-top: 5px;
  }
  .etiq {
    font: inherit;
    font-size: 13px;
    line-height: 1.5;
    border: 0;
    border-radius: var(--r-etiq);
    padding: 0 7px;
    background: var(--sunk);
    color: var(--text2);
    white-space: nowrap;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .etiq.ok {
    background: var(--ok-bg);
    color: var(--ok-ink);
  }
  .etiq.alerte {
    background: var(--warn-bg);
    color: var(--warn-ink);
  }
  button.etiq {
    cursor: pointer;
    text-decoration: underline;
    text-decoration-color: color-mix(in srgb, currentColor 40%, transparent);
    text-underline-offset: 2px;
  }
  .etape.ici .etiq:not(.ok, .alerte) {
    background: var(--white);
  }
  /* écran moyen (1366 × 768…) : plus serrée, chaque ligne sur une ligne et une seule rangée
     d'étiquettes, pour laisser la hauteur à la fiche et à l'aperçu */
  @media (max-width: 1500px), (max-height: 900px) {
    .frise {
      padding: 8px var(--e3);
    }
    .etape {
      padding: 5px 10px 6px;
      line-height: 1.3;
    }
    .etape.ici {
      padding: 4px 9px 5px;
    }
    .l {
      margin-top: 1px;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .pieces {
      margin-top: 1px;
    }
    .etiqs {
      flex-wrap: nowrap;
      overflow: hidden;
      margin-top: 3px;
    }
    .etiq {
      flex: 0 1 auto;
      min-width: 0;
    }
  }
  @container frise (max-width: 820px) {
    .etape {
      font-size: 13px;
    }
    .l2 {
      display: none;
    }
    .pieces {
      font-size: 14px;
    }
  }
  /* téléphone : la frise défile de côté */
  @media (max-width: 760px) {
    .frise {
      overflow-x: auto;
      padding: 8px var(--e3);
    }
    .etape {
      flex: 0 0 168px;
    }
  }
</style>
