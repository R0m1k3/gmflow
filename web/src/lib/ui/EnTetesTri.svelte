<script lang="ts">
  // Tri d'une liste étroite (#lib/tri.ts) : « Trier par [liste] » puis un bouton qui inverse le
  // sens. Choisir une colonne trie dans son sens habituel ; le bouton reprend la même colonne dans
  // l'autre sens. Le tri vit dans l'adresse et le serveur trie (la pagination suit le même ordre).
  // Le sens est dit en toutes lettres (infobulle et lecteurs d'écran), pas seulement par la flèche.
  import { lienTri, sensLisible, type ColonneTri, type TriChoisi } from '#lib/tri.ts';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import Icone from './Icone.svelte';

  let {
    colonnes,
    tri,
    retirer = []
  }: {
    colonnes: ColonneTri[];
    tri: TriChoisi;
    /** Paramètres retirés de l'adresse au changement (la fiche ouverte : `doc`, `mail`, `fiche`). */
    retirer?: string[];
  } = $props();

  let active = $derived(colonnes.find((c) => c.cle === tri.cle) ?? colonnes[0]);
  let sens = $derived(sensLisible(active.genre, tri.croissant));
  let inverse = $derived(sensLisible(active.genre, !tri.croissant));

  function choisir(cle: string) {
    void goto(lienTri(page.url, colonnes, cle, retirer), { replaceState: true });
  }
</script>

<div class="tri" role="group" aria-label="Trier la liste">
  <label class="tri-l" for="tri-colonne">Trier par</label>
  <select id="tri-colonne" class="tri-s" value={active.cle} onchange={(e) => choisir(e.currentTarget.value)}>
    {#each colonnes as c (c.cle)}<option value={c.cle}>{c.libelle}</option>{/each}
  </select>
  <a
    class="tri-sens"
    href={lienTri(page.url, colonnes, active.cle, retirer)}
    data-sveltekit-replacestate
    data-sveltekit-noscroll
    title="Trié {sens} : cliquer pour trier {inverse}"
    aria-label="Trié {sens}. Trier {inverse}"
  >
    <Icone nom={tri.croissant ? 'fleche-haut' : 'fleche-bas'} />
  </a>
</div>

<style>
  .tri {
    display: flex;
    align-items: center;
    gap: var(--e2);
    padding: 0 var(--e4) var(--e2);
    font-size: 14px;
  }
  .tri-l {
    flex: none;
    color: var(--muted);
    white-space: nowrap;
  }
  .tri-s {
    flex: 0 1 auto;
    min-width: 0;
    max-width: 100%;
    height: 32px;
    padding: 0 28px 0 10px;
    border: 1px solid var(--champ);
    border-radius: 8px;
    background-color: var(--white);
    color: var(--text);
    font: inherit;
    font-size: 14px;
    font-weight: 500;
  }
  .tri-sens {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--white);
    color: var(--text2);
  }
  .tri-sens:hover {
    background: var(--sunk);
    color: var(--text);
  }
  .tri-sens :global(svg.i) {
    width: 16px;
    height: 16px;
  }
  .tri-s:focus-visible,
  .tri-sens:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  @media (pointer: coarse) {
    .tri-s,
    .tri-sens {
      height: 44px;
    }
    .tri-sens {
      width: 44px;
    }
  }
</style>
