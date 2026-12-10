<script lang="ts">
  // Frise du cheminement, en haut de la pièce ouverte (au-dessus de la fiche et de l'aperçu) :
  // BL → Logiflow → Facture → Dext / Yooz, la même sur un BL et sur sa facture ; la case de la
  // pièce affichée est posée sur un fond vert « ici ». Style « rail » : un rond par étape
  // (✓ fait, ! à voir, vide pas encore) relié au suivant par un trait, vert une fois l'étape faite. Clic sur une case : la fiche montre son détail
  // (`onetape`) ; clic sur un n° souligné : la pièce s'ouvre sur sa page. Calcul : frise.ts.
  import type { CleEtape, EtapeFrise } from './frise.ts';

  let {
    etapes,
    onetape,
    onphenix
  }: {
    etapes: EtapeFrise[];
    onetape: (cle: CleEtape) => void;
    onphenix?: () => void;
  } = $props();

  /** Pièces montrées par case ; au-delà, « +N ». */
  const MAX = 2;
  const ETATS = { ok: 'fait', alerte: 'à voir', creux: 'pas encore' } as const;
  const SIGNES = { ok: '✓', alerte: '!', creux: '' } as const;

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
  <ol style="--n: {etapes.length}">
    {#each etapes as e (e.cle)}
      <li class="etape {e.etat}" class:ici={e.ici} data-etape={e.cle} aria-current={e.ici ? 'step' : undefined} title={[e.titre, ...e.pieces.map((p) => p.libelle), ...e.lignes, ...e.etiquettes.map((t) => t.texte)].join('\n')}>
        <span class="rond" aria-hidden="true">{SIGNES[e.etat]}</span>
        <div class="corps">
          <div class="tete">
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
        </div>
      </li>
    {/each}
  </ol>
</nav>

<style>
  .frise {
    flex: none;
    position: relative;
    container: frise / inline-size;
    padding: 14px var(--e4) 10px calc(var(--e4) + 10px);
    border-bottom: 1px solid var(--line);
    background: var(--white);
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(var(--n), minmax(0, 1fr));
  }
  .etape {
    position: relative;
    min-width: 0;
    padding-right: 14px;
    font-size: 15px;
    line-height: 1.35;
    color: var(--text);
    font-variant-numeric: tabular-nums;
  }
  /* le trait qui relie le rond au suivant */
  .etape::before {
    content: '';
    position: absolute;
    top: 11px;
    left: 24px;
    right: 0;
    height: 2px;
    background: var(--line);
  }
  .etape.ok::before {
    background: var(--accent);
  }
  .etape:last-child::before {
    display: none;
  }
  .rond {
    position: relative;
    z-index: 1;
    box-sizing: border-box;
    width: 24px;
    height: 24px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-size: 14px;
    font-weight: 700;
    line-height: 1;
    pointer-events: none;
  }
  .ok .rond {
    background: var(--accent);
    color: var(--white);
  }
  .alerte .rond {
    background: var(--warn-bg);
    color: var(--warn-ink);
    border: 2px solid var(--warn-line);
  }
  .creux .rond {
    background: var(--white);
    border: 2px solid var(--line2);
  }
  .ici .rond {
    box-shadow: 0 0 0 5px var(--accent-weak);
  }
  .corps {
    margin: 8px 0 0 -10px;
    padding: 6px 10px 8px;
    border-radius: 10px;
  }
  .ici .corps {
    background: var(--accent-weak);
  }
  .etape:not(.ici):hover .corps {
    background: var(--sunk);
  }
  .tete {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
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
  .ici .titre {
    color: var(--accent-ink);
    font-weight: 600;
  }
  .titre::after {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: 10px;
  }
  .titre:focus-visible {
    outline: none;
  }
  .titre:focus-visible::after {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .ici-m {
    flex: none;
    font-size: 13px;
    font-weight: 600;
    color: var(--white);
    background: var(--accent);
    border-radius: var(--r-etiq);
    padding: 0 6px;
  }
  .pieces {
    display: flex;
    flex-wrap: wrap;
    gap: 0 8px;
    margin-top: 1px;
    font-size: 16px;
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
    margin-top: 1px;
    overflow-wrap: anywhere;
    color: var(--text2);
  }
  .alerte .l1 {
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
    font-size: 14px;
    line-height: 1.5;
    border: 0;
    border-radius: var(--r-etiq);
    padding: 0 7px;
    background: var(--sunk);
    color: var(--text2);
    white-space: nowrap;
    /* pas de rétrécissement : une étiquette trop longue pour la ligne passe dessous, entière */
    flex: none;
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
  .ici .etiq:not(.ok, .alerte) {
    background: var(--white);
  }
  /* écran moyen (1366 × 768…) : plus serrée, chaque ligne sur une ligne et une seule rangée
     d'étiquettes, pour laisser la hauteur à la fiche et à l'aperçu */
  @media (max-width: 1500px), (max-height: 900px) {
    .frise {
      padding: 10px var(--e3) 6px calc(var(--e3) + 10px);
    }
    .corps {
      margin-top: 5px;
      padding: 4px 10px 5px;
    }
    .etape {
      line-height: 1.3;
    }
    .pieces {
      font-size: 15px;
    }
    .l {
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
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
      font-size: 14px;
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
      padding: 10px var(--e3) 6px calc(var(--e3) + 10px);
    }
    ol {
      grid-template-columns: repeat(var(--n), 168px);
    }
  }
</style>
