<script lang="ts">
  // Dépôt de PDF d'appels TTM (un ou plusieurs, glissés ou choisis) et suivi de leur lecture :
  // une ligne par fichier, « en cours de lecture » puis « rangé » ou « à ajouter à la main ».
  import { message, sonder } from '#lib/api.ts';
  import { societe } from '#lib/societe.svelte.ts';
  import type { DepotAppelTtm } from '#lib/types.ts';
  import Bandeau from '../Bandeau.svelte';
  import { appelsTtm, deposerPdf } from './ttm.ts';

  let { onlu, onouvre }: { onlu: () => void; onouvre: (appelId: number) => void } = $props();

  let suivi = $state<DepotAppelTtm[]>([]);
  let erreur = $state('');
  let survol = $state(false);
  let entree = $state<HTMLInputElement>();
  let attente = $state(false);
  let vus = new Set<number>();

  async function charger() {
    suivi = await appelsTtm.depots(societe.id);
    const nouveaux = suivi.filter((d) => d.appel_id !== null && !vus.has(d.document_id));
    for (const d of suivi) if (d.etat === 'lu' || d.etat === 'ignore' || d.etat === 'erreur') vus.add(d.document_id);
    if (nouveaux.length) onlu();
    attente = suivi.some((d) => d.etat === 'a_lire' || d.etat === 'en_cours');
  }

  async function deposer(fichiers: FileList | File[]) {
    erreur = '';
    const pdfs = [...fichiers].filter((f) => f.type === 'application/pdf' || /\.pdf$/i.test(f.name));
    if (pdfs.length < [...fichiers].length) erreur = 'Seuls les fichiers PDF sont pris : les autres ont été laissés de côté.';
    for (const f of pdfs) {
      try {
        const r = await deposerPdf(f);
        if (r.deja) erreur = `${f.name} avait déjà été déposé : rien de plus à lire.`;
      } catch (x) {
        erreur = x instanceof Error ? x.message : message(x);
      }
    }
    attente = true;
    await charger().catch(() => {});
  }

  $effect(() => {
    // Les dépôts suivent la société choisie en haut (ceux pas encore lus restent visibles partout).
    void societe.id;
    void charger().catch(() => {});
    return sonder(async () => {
      await charger();
      return attente;
    }, 2500);
  });

  const ETATS: Record<string, string> = {
    a_lire: 'En attente de lecture',
    en_cours: 'Lecture en cours',
    lu: 'Lu',
    ignore: 'Lu',
    erreur: 'Lecture en échec'
  };
</script>

<section class="depot" aria-labelledby="t-depot">
  <h3 id="t-depot">Déposer des appels (PDF)</h3>
  <div
    class="zone"
    class:survol
    role="group"
    aria-label="Zone de dépôt"
    ondragover={(e) => {
      e.preventDefault();
      survol = true;
    }}
    ondragleave={() => (survol = false)}
    ondrop={(e) => {
      e.preventDefault();
      survol = false;
      if (e.dataTransfer?.files.length) void deposer(e.dataTransfer.files);
    }}
  >
    <p>Glissez un ou plusieurs appels de facture TTM ici.</p>
    <button type="button" class="btn" onclick={() => entree?.click()}>Choisir des PDF</button>
    <input
      bind:this={entree}
      type="file"
      accept="application/pdf,.pdf"
      multiple
      hidden
      onchange={(e) => {
        const f = e.currentTarget.files;
        if (f?.length) void deposer(f);
        e.currentTarget.value = '';
      }}
    />
  </div>
  {#if erreur}<Bandeau ton="attention">{erreur}</Bandeau>{/if}
  {#if suivi.length}
    <ul class="suivi">
      {#each suivi.slice(0, 8) as d (d.document_id)}
        <li>
          <span class="nom">{d.nom}</span>
          <span class="etat">
            {#if d.appel_id}
              <button type="button" class="lien" onclick={() => onouvre(d.appel_id!)}>Rangé : ouvrir</button>
            {:else}
              {ETATS[d.etat] ?? d.etat}{d.message ? ` : ${d.message}` : ''}
            {/if}
          </span>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .depot {
    display: flex;
    flex-direction: column;
    gap: var(--e3);
    padding: var(--e4);
    border-bottom: 1px solid var(--line);
  }
  h3 {
    font-size: 16px;
    font-weight: 500;
  }
  .zone {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--e2);
    padding: var(--e4);
    border: 2px dashed var(--line);
    border-radius: var(--r2);
    background: var(--white);
    font-size: 15px;
  }
  .zone p {
    margin: 0;
  }
  .zone.survol {
    border-color: var(--accent);
    background: var(--pane);
  }
  .suivi {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 14px;
  }
  .suivi li {
    display: flex;
    justify-content: space-between;
    gap: var(--e3);
  }
  .nom {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .etat {
    text-align: right;
    color: var(--text2);
  }
  .lien {
    border: 0;
    background: none;
    padding: 0;
    font-size: 14px;
    color: var(--accent);
    text-decoration: underline;
    cursor: pointer;
  }
</style>
