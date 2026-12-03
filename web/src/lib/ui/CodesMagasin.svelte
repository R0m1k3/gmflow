<script lang="ts">
  // Fiche fournisseur sans code BO Phénix (admin) : codes du serveur du magasin (Apiflow) les plus
  // ressemblants, et recherche par code ou par nom. « Associer » remplit le code de la fiche et
  // lui donne le nom du magasin ; un code déjà pris par une autre fiche = même fournisseur :
  // « Fusionner » (après confirmation) verse cette fiche dans l'autre.
  // Rien ne s'affiche tant que les fournisseurs du magasin ne sont pas copiés.
  import { api, message } from '#lib/api.ts';
  import Aide from './Aide.svelte';
  import type { AssociationCode, CodesMagasin, ResultatAssociation, SuggestionCode } from '#lib/types.ts';
  import Bandeau from './Bandeau.svelte';
  import Confirmation from './Confirmation.svelte';

  let {
    id,
    onassocie,
    onfusion
  }: {
    id: number;
    onassocie: () => Promise<void> | void;
    /** Fiche fusionnée dans celle qui avait déjà le code : ouvrir `cible`. */
    onfusion: (cible: number, documents: number) => Promise<void> | void;
  } = $props();

  let aFusionner = $state<SuggestionCode | null>(null);
  let confirmation = $state(false);

  let codes = $state<CodesMagasin | null>(null);
  let q = $state('');
  let erreur = $state('');
  let enCours = $state<string | null>(null);

  $effect(() => {
    const cherche = q.trim();
    const fiche = id;
    const t = setTimeout(
      () => {
        api
          .get<CodesMagasin>(`/api/admin/fournisseurs/${fiche}/codes-magasin${cherche ? `?q=${encodeURIComponent(cherche)}` : ''}`)
          .then((c) => {
            if (fiche === id) codes = c;
          })
          .catch((e) => (erreur = message(e)));
      },
      cherche ? 200 : 0
    );
    return () => clearTimeout(t);
  });

  async function associer(code: string) {
    erreur = '';
    enCours = code;
    try {
      const r = await api.post<ResultatAssociation>(`/api/admin/fournisseurs/${id}/code-magasin`, { code } satisfies AssociationCode);
      if (r.fusionnee) await onfusion(r.id, r.documents);
      else await onassocie();
    } catch (e) {
      erreur = message(e);
      throw e;
    } finally {
      enCours = null;
    }
  }

  function demanderFusion(s: SuggestionCode) {
    aFusionner = s;
    confirmation = true;
  }
</script>

{#if codes && codes.nombre > 0}
  <section class="codes" aria-label="Code BO Phénix à associer">
    <div class="tete">
      <h3>Code BO Phénix à associer<Aide sujet="code_bo" /></h3>
      <span class="t2 nb"><span class="num">{codes.nombre}</span> fournisseurs au magasin</span>
    </div>
    {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
    <input type="search" bind:value={q} placeholder="Chercher un code ou un nom au magasin" aria-label="Chercher un fournisseur du magasin" />
    {#if codes.suggestions.length}
      <ul>
        {#each codes.suggestions as s (s.code)}
          <li>
            <span class="code num">{s.code}</span>
            <span class="nom">
              {s.nom ?? '—'}
              <span class="det">
                {#if s.raison}{s.raison}{/if}{#if s.raison && (s.email || s.nb_articles)}{' · '}{/if}{#if s.email}{s.email}{:else if s.nb_articles}<span class="num">{s.nb_articles}</span> articles{/if}
              </span>
              {#if s.deja_pris_par}<span class="etiquette att">déjà le code de {s.deja_pris_par}</span>{/if}
            </span>
            <button
              type="button"
              class="btn"
              class:principal={!s.deja_pris_par && s.score >= 0.95}
              class:en-cours={enCours === s.code}
              disabled={enCours !== null}
              onclick={() => (s.deja_pris_par ? demanderFusion(s) : associer(s.code).catch(() => {}))}
              >{s.deja_pris_par ? 'Fusionner' : 'Associer'}</button
            >
          </li>
        {/each}
      </ul>
    {:else}
      <p class="t2 rien">{q.trim() ? 'Aucun fournisseur du magasin ne correspond.' : 'Aucun fournisseur du magasin ne ressemble à cette fiche : cherchez-le par son code ou son nom.'}</p>
    {/if}
  </section>
  {#if aFusionner}
    <Confirmation
      bind:ouvert={confirmation}
      titre="Même fournisseur que {aFusionner.deja_pris_par} ?"
      libelle="Fusionner"
      danger
      onconfirmer={() => associer(aFusionner!.code)}
    >
      <p>
        Le code <span class="num">{aFusionner.code}</span> est déjà celui de {aFusionner.deja_pris_par}. Cette fiche y est fusionnée : ses documents,
        identifiants et domaines y passent, et son nom devient un autre nom de {aFusionner.deja_pris_par}.
      </p>
      <p>La fiche gardée prend le nom du magasin{aFusionner.nom ? ` : « ${aFusionner.nom} »` : ''}.</p>
    </Confirmation>
  {/if}
{/if}

<style>
  /* Encadré Sauge (fond sauge pâle, 12 px) sous les lignes de la fiche. */
  .codes {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px 20px;
    border-radius: var(--r3);
    background: var(--pane);
    box-shadow: 0 0 0 1px var(--line);
  }
  .tete {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 4px 12px;
    justify-content: space-between;
  }
  h3 {
    margin: 0;
    font-size: 16px;
    font-weight: 500;
  }
  .nb {
    font-size: 15px;
  }
  input {
    height: 40px;
    background: var(--white);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 12px 0;
    border-top: 1px solid var(--line);
  }
  .code {
    min-width: 64px;
    font-weight: 500;
  }
  .nom {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .det {
    font-size: 15px;
    color: var(--text2);
  }
  .rien {
    font-size: 15px;
  }
  li .btn {
    flex: none;
  }
  @media (max-width: 760px) {
    li {
      flex-wrap: wrap;
      gap: 8px 12px;
    }
    .code {
      min-width: 0;
    }
  }
</style>
