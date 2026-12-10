<script lang="ts">
  // Hors de Réglages, la page reprend la classe `reglages` et les styles des sujets, cartes et formulaires
  // du layout de Réglages (copiés ici : ce CSS n'est chargé qu'avec cette route).
  import RtmpContrats from '#lib/ui/RtmpContrats.svelte';
</script>

<div class="page etroite reglages">
  <RtmpContrats />
</div>

<style>
  .reglages :global(.sujet) {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    scroll-margin-top: var(--e6);
  }
  .reglages :global(.sujet > *) {
    margin-top: 0;
    margin-bottom: 0;
  }
  .reglages :global(.sujet-h) {
    display: flex;
    align-items: center;
    gap: var(--e3);
    flex-wrap: wrap;
    min-height: 32px;
  }
  .reglages :global(.sujet-h h2) {
    font-size: 22px;
    line-height: 1.3;
    font-weight: 500;
    margin: 0;
  }
  .reglages :global(.sujet .lead) {
    color: var(--text2);
    font-size: 16px;
    line-height: 1.45;
    max-width: 560px;
    text-wrap: pretty;
  }
  .reglages :global(.sujet-h + .lead) {
    margin-top: calc(4px - var(--e4));
  }
  .reglages :global(.sous-titre) {
    font-size: 17px;
    font-weight: 500;
    line-height: 1.4;
  }
  .reglages :global(.sujet > .sous-titre ~ .sous-titre) {
    margin-top: var(--e2);
  }

  /* Encadré à lignes : rayon 12, bord #DDE2DA, filets #ECEFE9 entre les lignes. */
  .reglages :global(.carte-r) {
    display: flex;
    flex-direction: column;
    border-radius: var(--r3);
    box-shadow: 0 0 0 1px var(--line);
    background: var(--white);
    overflow: hidden;
  }
  .reglages :global(.carte-r > * + *) {
    border-top: 1px solid var(--line-faint);
  }
  .reglages :global(.rang) {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--e4);
    padding: var(--e4) var(--e5);
    flex-wrap: wrap;
    color: var(--text);
    text-decoration: none;
  }
  .reglages :global(a.rang),
  .reglages :global(button.rang) {
    transition: background-color var(--vite) var(--ease);
  }
  .reglages :global(a.rang:hover),
  .reglages :global(button.rang:hover) {
    background: var(--pane);
    color: var(--text);
  }
  .reglages :global(button.rang) {
    width: 100%;
    border: 0;
    background: none;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .reglages :global(.rang:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .reglages :global(.rang .g) {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    flex: 1 1 260px;
  }
  .reglages :global(.rang .t) {
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .reglages :global(.rang .s) {
    font-size: 15px;
    line-height: 1.45;
    color: var(--text2);
    overflow-wrap: anywhere;
  }
  .reglages :global(.rang .m) {
    font-size: 14px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .reglages :global(.rang .d) {
    display: flex;
    align-items: center;
    gap: var(--e3);
    flex-wrap: wrap;
  }
  .reglages :global(.rang .chev) {
    color: var(--muted);
    flex: none;
  }
  .reglages :global(.rang .alerte-l) {
    font-size: 15px;
  }
  /* Action discrète en lien vert (Modifier, Se déconnecter, Supprimer). */
  .reglages :global(.lien-a) {
    border: 0;
    background: none;
    padding: 0;
    font: inherit;
    font-size: 15px;
    font-weight: 500;
    color: var(--accent);
    cursor: pointer;
    white-space: nowrap;
    text-decoration: none;
  }
  .reglages :global(.lien-a:hover) {
    color: var(--accent-ink);
    text-decoration: underline;
  }
  .reglages :global(.lien-a:disabled) {
    color: var(--muted);
    cursor: default;
    text-decoration: none;
  }
  /* Repli dans un encadré : même marge que les lignes. */
  .reglages :global(.carte-r > .repli) {
    border-bottom: 0;
  }
  .reglages :global(.carte-r > .repli > summary) {
    padding: var(--e4) var(--e5);
    min-height: 0;
    font-size: 15px;
  }
  .reglages :global(.carte-r > .repli > summary:hover) {
    background: var(--pane);
  }
  .reglages :global(.carte-r > .repli > .dedans) {
    padding: var(--e1) var(--e5) var(--e5);
    overflow-x: auto;
  }
  .reglages :global(.ligne.fixe) {
    cursor: default;
  }
  .reglages :global(.ligne.fixe:hover) {
    background: none;
  }
  /* Formulaire ouvert en place (dans un encadré ou seul). */
  .reglages :global(.edition) {
    padding: var(--e5);
    background: var(--white);
  }
  .reglages :global(.sujet > .edition) {
    border-radius: var(--r3);
    box-shadow: 0 0 0 1px var(--line);
  }
  .reglages :global(.edition h3) {
    font-size: 17px;
    font-weight: 500;
    margin: 0 0 var(--e4);
  }
  .reglages :global(.edition > .bandeau) {
    margin-bottom: var(--e4);
  }
  .reglages :global(.form-f) {
    display: flex;
    gap: var(--e3);
    align-items: center;
    margin-top: var(--e5);
    flex-wrap: wrap;
  }
  .reglages :global(.sujet > .form-f) {
    margin-top: 0;
  }

</style>
