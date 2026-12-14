<script lang="ts">
  // Fiche d'un appel TTM : cheminement, contrôles, lignes à gauche ; le PDF de l'appel à droite (ou
  // dessous sur un écran étroit). Un seul bouton principal, « Facturer et envoyer… » : il crée le
  // brouillon de la facture de rachat puis ouvre la confirmation qui l'émet et l'envoie à TTM
  // (EmettreEnvoyer). Les autres gestes (brouillon seul, corriger, déjà facturé, écarter) sont
  // repliés sous « Autres gestes ».
  import { message } from '#lib/api.ts';
  import { dateSimple } from '#lib/format.ts';
  import type { FicheAppelTtm } from '#lib/types.ts';
  import Bandeau from '../Bandeau.svelte';
  import EmettreEnvoyer from '../EmettreEnvoyer.svelte';
  import Repli from '../Repli.svelte';
  import Etiquette from '../Etiquette.svelte';
  import Montant from '../Montant.svelte';
  import AppelFormulaire from './AppelFormulaire.svelte';
  import AppelFrise from './AppelFrise.svelte';
  import { appelsTtm, ETATS, SOURCES, tonnes } from './ttm.ts';

  let { fiche, onchange }: { fiche: FicheAppelTtm; onchange: (f: FicheAppelTtm) => void } = $props();

  let enCours = $state(false);
  let erreur = $state('');
  let edition = $state(false);
  let externe = $state('');
  let demandeExterne = $state(false);
  let info = $state('');
  let infoTon = $state<'ok' | 'attention'>('ok');
  let autres = $state(false);
  let chaine = $state<ReturnType<typeof EmettreEnvoyer>>();

  let etat = $derived(ETATS[fiche.etat] ?? { libelle: fiche.etat, ton: 'neutre' as const });
  let bloquantes = $derived(fiche.alertes.filter((a) => a.gravite === 'bloquant'));
  let avertissements = $derived(fiche.alertes.filter((a) => a.gravite !== 'bloquant'));
  let verrou = $derived(fiche.etat === 'brouillon' || fiche.etat === 'facturee' || fiche.etat === 'deja_facture');
  let peutFacturer = $derived(['pret', 'a_verifier'].includes(fiche.etat) && bloquantes.length === 0);

  async function agir(f: () => Promise<void>) {
    enCours = true;
    erreur = '';
    try {
      await f();
    } catch (x) {
      erreur = message(x);
    } finally {
      enCours = false;
    }
  }

  const facturer = () =>
    agir(async () => {
      const r = await appelsTtm.facturer(fiche.id);
      onchange(r.appel);
    });
  /** Crée le brouillon s'il n'existe pas encore, puis demande la confirmation qui émet et envoie. */
  const facturerEtEnvoyer = () =>
    agir(async () => {
      info = '';
      let factureId = fiche.facture_id;
      if (!factureId) {
        const r = await appelsTtm.facturer(fiche.id);
        factureId = r.facture_id;
        onchange(r.appel);
      }
      await chaine?.ouvrir(factureId);
    });
  async function enchaine(texte: string, envoiDemande: boolean) {
    info = texte;
    infoTon = envoiDemande ? 'ok' : 'attention';
    onchange(await appelsTtm.fiche(fiche.id));
  }
  const changer = (statut: string, facture_externe: string | null = null) =>
    agir(async () => {
      onchange(await appelsTtm.statut(fiche.id, { statut, facture_externe }));
      demandeExterne = false;
    });
</script>

{#if edition}
  <AppelFormulaire
    {fiche}
    onenregistre={(f) => {
      edition = false;
      onchange(f);
    }}
    onannule={() => (edition = false)}
  />
{:else}
  <div class="fiche-appel">
    <div class="texte">
      <header>
        <h2>Appel {fiche.numero}</h2>
        <Etiquette ton={etat.ton}>{etat.libelle}</Etiquette>
      </header>
      <p class="muted meta">
        {fiche.societe ?? 'Société à choisir'} · {fiche.date_appel ? dateSimple(fiche.date_appel) : 'sans date'} ·
        {SOURCES[fiche.source] ?? fiche.source}{fiche.compte ? ` · compte ${fiche.compte}` : ''}
      </p>

      <AppelFrise {fiche} />

      {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
      {#if info}<Bandeau ton={infoTon} role="status">{info}</Bandeau>{/if}
      {#each bloquantes as a (a.code + a.message)}
        <Bandeau ton="erreur" titre="À corriger avant de facturer">{a.message}</Bandeau>
      {/each}
      {#each avertissements as a (a.code + a.message)}
        <Bandeau ton="attention">{a.message}</Bandeau>
      {/each}
      {#if fiche.etat === 'deja_facture'}
        <Bandeau ton="info">
          Facturé hors GMFlow{fiche.facture_externe ? ` (facture ${fiche.facture_externe})` : ''} : l'appel compte dans le solde
          du mois sans créer de facture.
        </Bandeau>
      {/if}

      <section aria-labelledby="t-lignes">
        <h3 id="t-lignes">Matières</h3>
        <div class="defile">
          <table class="tableau-appel">
            <thead>
              <tr><th>Date</th><th>Matière</th><th class="d">Tonnes</th><th class="d">Prix / T</th><th class="d">Montant HT</th></tr>
            </thead>
            <tbody>
              {#each fiche.lignes as l (l.id)}
                <tr>
                  <td class="num">{l.date_ligne ? dateSimple(l.date_ligne) : '—'}</td>
                  <td>{l.matiere}</td>
                  <td class="d num">{tonnes(l.quantite)}</td>
                  <td class="d"><Montant valeur={l.prix_tonne} /></td>
                  <td class="d"><Montant valeur={l.montant_ht} /></td>
                </tr>
              {:else}
                <tr><td colspan="5" class="muted">Aucune ligne lue : ajoutez-les avec « Corriger ».</td></tr>
              {/each}
            </tbody>
            <tfoot>
              <tr><th colspan="4" scope="row">Total HT</th><td class="d"><Montant valeur={fiche.total_ht} /></td></tr>
              <tr><th colspan="4" scope="row">TVA (autoliquidation)</th><td class="d"><Montant valeur={fiche.total_tva ?? 0} /></td></tr>
            </tfoot>
          </table>
        </div>
        {#if fiche.conditions}<p class="muted">Conditions : {fiche.conditions}</p>{/if}
        {#if fiche.note}<p class="muted">Note : {fiche.note}</p>{/if}
      </section>

      {#if fiche.facture_id}
        <p>
          Facture de rachat <b class="num">{fiche.facture_numero ?? `n° ${fiche.facture_id}`}</b>
          {#if fiche.facture_statut}({fiche.facture_statut}){/if} :
          <a href="/api/facturation/factures/{fiche.facture_id}/pdf" target="_blank" rel="noopener">voir le PDF</a>
        </p>
      {/if}
      {#if demandeExterne}
        <div class="externe">
          <label>
            N° de la facture déjà émise hors GMFlow (facultatif)
            <input type="text" bind:value={externe} placeholder="FA2611-0012" />
          </label>
          <button type="button" class="btn principal" disabled={enCours} onclick={() => changer('deja_facture', externe.trim() || null)}>
            Confirmer « déjà facturé »
          </button>
          <button type="button" class="btn" onclick={() => (demandeExterne = false)}>Annuler</button>
        </div>
      {/if}

      <div class="actions">
        {#if peutFacturer}
          <button type="button" class="btn principal" disabled={enCours} onclick={facturerEtEnvoyer}>Facturer et envoyer…</button>
        {:else if fiche.facture_id && fiche.facture_statut === 'brouillon'}
          <button type="button" class="btn principal" disabled={enCours} onclick={facturerEtEnvoyer}>Émettre et envoyer…</button>
        {/if}
        {#if fiche.facture_id}
          <!-- La fiche de la facture, pas son PDF : `goto` vers /api ne mène nulle part (route hors de l'appli). -->
          <a class="btn" href="/facturation/factures?id={fiche.facture_id}">Ouvrir la facture</a>
        {/if}
        {#if fiche.etat === 'ecarte' || fiche.etat === 'deja_facture'}
          <button type="button" class="btn" disabled={enCours} onclick={() => changer('ouvert')}>Rouvrir</button>
        {/if}
      </div>
      {#if !verrou && fiche.etat !== 'ecarte'}
        <div class="replis">
          <Repli titre="Autres gestes" resume="brouillon seul, corriger, déjà facturé, écarter" bind:ouvert={autres}>
            <div class="actions">
              {#if peutFacturer}
                <button type="button" class="btn" disabled={enCours} onclick={facturer}>Créer le brouillon sans l’envoyer</button>
              {/if}
              <button type="button" class="btn" disabled={enCours} onclick={() => (edition = true)}>Corriger</button>
              <button type="button" class="btn" disabled={enCours} onclick={() => (demandeExterne = true)}>Déjà facturé hors GMFlow</button>
              <button type="button" class="btn" disabled={enCours} onclick={() => changer('ecarte')}>Écarter</button>
            </div>
          </Repli>
        </div>
      {/if}
    </div>
    <div class="apercu">
      {#if fiche.avec_pdf}
        <iframe title="PDF de l'appel {fiche.numero}" src={appelsTtm.urlPdf(fiche.id)}></iframe>
      {:else}
        <p class="muted">Pas de PDF gardé pour cet appel (saisi à la main).</p>
      {/if}
    </div>
  </div>
{/if}
<EmettreEnvoyer bind:this={chaine} onfait={(r) => enchaine(r.texte, r.envoiDemande)} />

<style>
  .fiche-appel {
    display: grid;
    grid-template-columns: minmax(0, 1.1fr) minmax(0, 1fr);
    gap: var(--e6);
    align-items: start;
  }
  .texte {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    min-width: 0;
  }
  header {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--e3);
  }
  h2 {
    font-size: 22px;
    font-weight: 500;
  }
  h3 {
    font-size: 18px;
    font-weight: 500;
    margin-bottom: var(--e2);
  }
  .meta {
    margin: 0;
  }
  .defile {
    overflow-x: auto;
    border-radius: var(--r2);
    box-shadow: 0 0 0 1px var(--line);
    background: var(--white);
  }
  .tableau-appel {
    width: 100%;
    border-collapse: collapse;
    font-size: 15px;
  }
  .tableau-appel th,
  .tableau-appel td {
    padding: 8px 12px;
    text-align: left;
    font-weight: 400;
    border-bottom: 1px solid var(--line);
  }
  .tableau-appel thead th {
    font-size: 14px;
    color: var(--muted);
  }
  .tableau-appel tfoot th {
    text-align: right;
    font-weight: 500;
  }
  .tableau-appel .d {
    text-align: right;
    white-space: nowrap;
  }
  .actions,
  .externe {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--e3);
  }
  .externe label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 15px;
  }
  .apercu {
    position: sticky;
    top: 0;
    min-height: 480px;
    border-radius: var(--r2);
    box-shadow: 0 0 0 1px var(--line);
    background: var(--white);
    overflow: hidden;
  }
  .apercu iframe {
    display: block;
    width: 100%;
    height: min(80vh, 900px);
    border: 0;
  }
  .apercu p {
    padding: var(--e4);
  }
  @media (max-width: 1200px) {
    .fiche-appel {
      grid-template-columns: minmax(0, 1fr);
    }
    .apercu {
      position: static;
    }
  }
</style>
