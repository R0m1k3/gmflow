<script lang="ts">
  // Facturation > Palettes BMB (administrateurs) : BMB rachète les palettes du magasin. On saisit le
  // nombre de palettes Europe et perdues d'un enlèvement, GMFlow crée le brouillon, puis « Émettre et
  // envoyer » demande sa confirmation. En dessous, les factures BMB de la société choisie en haut.
  import { api, message, requete } from '#lib/api.ts';
  import { libelleStatut, tonStatut, totaux } from '#lib/facturation.ts';
  import { dateSimple } from '#lib/format.ts';
  import { nomCourtSociete } from '#lib/libelles.ts';
  import { session } from '#lib/session.svelte.ts';
  import { societe } from '#lib/societe.svelte.ts';
  import type { EcranPalettes, FacturePalettesCreee } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Chargement from '#lib/ui/Chargement.svelte';
  import EmettreEnvoyer from '#lib/ui/EmettreEnvoyer.svelte';
  import ErreurAction from '#lib/ui/ErreurAction.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import Montant from '#lib/ui/Montant.svelte';
  import { lireNombre } from '#lib/ui/palettesOutils.ts';
  import Refus from '#lib/ui/RefusAdmin.svelte';

  let admin = $derived(session.moi?.role === 'admin');
  let ecran = $state<EcranPalettes | null>(null);
  let erreurEcran = $state<unknown>(null);
  let erreur = $state('');
  let info = $state<{ ton: 'ok' | 'attention'; texte: string; id: number } | null>(null);
  let enCours = $state(false);
  let chaine = $state<ReturnType<typeof EmettreEnvoyer>>();

  let jour = $state('');
  let saisie = $state({ europe: '', perdue: '' });

  async function charger() {
    const s = societe.id;
    try {
      const e = await api.get<EcranPalettes>(`/api/facturation/palettes${requete({ societe_id: s })}`);
      if (s !== societe.id) return;
      ecran = e;
      if (!jour) jour = e.aujourdhui;
      erreurEcran = null;
    } catch (x) {
      erreurEcran = x;
    }
  }
  $effect(() => {
    void societe.id;
    info = null;
    if (admin) void charger();
  });

  const TYPES = [
    { cle: 'europe', nom: 'Palette Europe' },
    { cle: 'perdue', nom: 'Palette perdue' }
  ] as const;
  let nombres = $derived({ europe: lireNombre(saisie.europe), perdue: lireNombre(saisie.perdue) });
  let mauvais = $derived(nombres.europe === null || nombres.perdue === null);
  const ligne = (cle: 'europe' | 'perdue') => ({
    quantite: nombres[cle] ?? 0,
    prix_unitaire_ht: ecran?.tarifs[cle] ?? 0,
    taux_tva: ecran?.taux_tva ?? 0
  });
  let total = $derived(totaux(TYPES.map((t) => ligne(t.cle))));
  let prixRegles = $derived(!!ecran && ecran.tarifs.europe !== null && ecran.tarifs.perdue !== null);
  let pret = $derived(
    !!ecran?.client && prixRegles && societe.id !== null && !!jour && !mauvais && (nombres.europe ?? 0) + (nombres.perdue ?? 0) > 0
  );
  // Prévenir d'un doublon seulement pendant une saisie (pas sur le formulaire vidé par la facture du jour).
  let deja = $derived(
    (nombres.europe || nombres.perdue) && !enCours
      ? (ecran?.factures.find((f) => f.type === 'facture' && f.statut !== 'annulee' && f.date_enlevement === jour) ?? null)
      : null
  );

  async function facturer(envoyer: boolean) {
    if (!pret || societe.id === null || enCours) return;
    enCours = true;
    erreur = '';
    info = null;
    try {
      const r = await api.post<FacturePalettesCreee>('/api/facturation/palettes/facture', {
        societe_id: societe.id,
        date_enlevement: jour,
        europe: nombres.europe,
        perdue: nombres.perdue
      });
      saisie = { europe: '', perdue: '' };
      jour = ecran?.aujourdhui ?? '';
      info = { ton: 'ok', texte: 'Brouillon créé.', id: r.facture_id };
      await charger();
      if (envoyer) await chaine?.ouvrir(r.facture_id);
    } catch (x) {
      erreur = message(x);
    } finally {
      enCours = false;
    }
  }
  const urlFacture = (id: number) => `/facturation/factures?id=${id}`;
  const nombre = (v: number) => (v ? v.toLocaleString('fr-FR') : '—');
</script>

<svelte:head><title>Palettes BMB · GMFlow</title></svelte:head>

{#if session.moi && !admin}
  <div class="page"><Refus /></div>
{:else}
  <div class="page etroite">
    <div class="page-h"><h1>Palettes BMB</h1></div>
    <p class="lead">
      BMB rachète nos palettes : comptez-les, GMFlow fait la facture.
      <a href="/reglages/facturation#palettes-bmb">Changer les prix</a>
    </p>

    {#if erreurEcran}
      <ErreurAction erreur={erreurEcran} titre="Page non chargée." onreessayer={charger} />
    {:else if !ecran}
      <Chargement />
    {:else}
      <div class="avis">
        {#if !ecran.client}
          <Bandeau ton="attention" titre="La fiche client de BMB manque.">
            Créez-la dans <a href="/facturation/clients">Clients</a>, avec son adresse et son e-mail. Son nom doit commencer par « BMB ».
          </Bandeau>
        {:else if !ecran.client.courriels.length}
          <Bandeau ton="attention" titre="BMB n’a pas d’adresse e-mail.">
            La facture sera émise mais pas envoyée : ajoutez l’adresse dans <a href="/facturation/clients">Clients</a>.
          </Bandeau>
        {/if}
        {#if !prixRegles}
          <Bandeau ton="attention" titre="Les prix des palettes ne sont pas réglés.">
            Indiquez-les une fois dans <a href="/reglages/facturation#palettes-bmb">Réglages, Facturation</a>.
          </Bandeau>
        {/if}
        {#if societe.id === null}
          <Bandeau ton="attention">Choisissez en haut la société qui a remis les palettes : c’est elle qui facture.</Bandeau>
        {/if}
        {#if info}
          <Bandeau ton={info.ton} role="status">{info.texte} <a href={urlFacture(info.id)}>Ouvrir la facture</a></Bandeau>
        {/if}
      </div>

      <form
        class="saisie"
        aria-labelledby="pal-titre"
        onsubmit={(e) => {
          e.preventDefault();
          void facturer(true);
        }}
      >
        <div class="tete">
          <h2 id="pal-titre">Nouvel enlèvement</h2>
          <label class="date">Enlevé le <input type="date" bind:value={jour} max={ecran.aujourdhui} required /></label>
        </div>
        <div class="pal titres" aria-hidden="true">
          <span>Palette</span><span class="d">Nombre</span><span class="d">Prix HT</span><span class="d">Total HT</span>
        </div>
        {#each TYPES as t (t.cle)}
          {@const l = ligne(t.cle)}
          <div class="pal">
            <label class="nom" for="pal-{t.cle}">{t.nom}</label>
            <input
              id="pal-{t.cle}"
              class="num"
              inputmode="numeric"
              autocomplete="off"
              placeholder="0"
              aria-invalid={nombres[t.cle] === null ? 'true' : undefined}
              bind:value={saisie[t.cle]}
            />
            <span class="d prix">× <Montant valeur={ecran.tarifs[t.cle]} /></span>
            <span class="d fort"><Montant valeur={totaux([l]).ht} /></span>
          </div>
        {/each}
        {#if mauvais}<div class="mot"><Bandeau ton="erreur">Le nombre de palettes est un nombre entier.</Bandeau></div>{/if}
        {#if deja}
          <div class="mot">
            <Bandeau ton="attention">
              Un enlèvement du {dateSimple(jour)} existe déjà ({deja.numero ?? 'brouillon'}).
              <a href={urlFacture(deja.id)}>L’ouvrir</a>
            </Bandeau>
          </div>
        {/if}
        {#if erreur}<div class="mot"><Bandeau ton="erreur">{erreur}</Bandeau></div>{/if}
        <div class="fin">
          <div class="totaux" aria-live="polite">
            <span>HT <b><Montant valeur={total.ht} /></b></span>
            <span>TVA {ecran.taux_tva} % <b><Montant valeur={total.tva} /></b></span>
            <span>TTC <b><Montant valeur={total.ttc} /></b></span>
          </div>
          <div class="actions">
            <button type="button" class="btn" disabled={!pret || enCours} onclick={() => facturer(false)}>Garder en brouillon</button>
            <button type="submit" class="btn principal" class:en-cours={enCours} disabled={!pret || enCours}>Facturer et envoyer…</button>
          </div>
        </div>
      </form>

      <h2 class="h-liste">Factures BMB</h2>
      {#if !ecran.factures.length}
        <p class="t2">Aucune facture de palettes pour le moment.</p>
      {:else}
        <div class="defile">
          <table>
            <thead>
              <tr>
                <th>Facture</th><th>Enlevé le</th><th class="d">Europe</th><th class="d">Perdues</th><th class="d">TTC</th><th>État</th><th></th>
              </tr>
            </thead>
            <tbody>
              {#each ecran.factures as f (f.id)}
                <tr>
                  <td>
                    <a href={urlFacture(f.id)}>{f.numero ?? (f.type === 'avoir' ? 'Brouillon d’avoir' : 'Brouillon')}</a>
                    {#if societe.id === null}<span class="t2 soc">{nomCourtSociete(f.societe)}</span>{/if}
                  </td>
                  <td class="num">{f.date_enlevement ? dateSimple(f.date_enlevement) : '—'}</td>
                  <td class="d num">{nombre(f.europe)}</td>
                  <td class="d num">{nombre(f.perdue)}</td>
                  <td class="d"><Montant valeur={f.total_ttc} avoir={f.type === 'avoir'} /></td>
                  <td>
                    {#if f.type === 'avoir'}<Etiquette ton="neutre">Avoir</Etiquette>{/if}
                    <Etiquette ton={tonStatut(f.statut)}>{libelleStatut(f.statut)}</Etiquette>
                  </td>
                  <td class="d">
                    {#if f.statut === 'brouillon' && f.type === 'facture'}
                      <button type="button" class="btn sm" onclick={() => chaine?.ouvrir(f.id)}>Émettre et envoyer…</button>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    {/if}
    <EmettreEnvoyer
      bind:this={chaine}
      onfait={async (r) => {
        info = { ton: r.envoiDemande ? 'ok' : 'attention', texte: r.texte, id: r.factureId };
        await charger();
      }}
    />
  </div>
{/if}

<style>
  .avis {
    display: flex;
    flex-direction: column;
    gap: var(--e3);
  }
  .avis:not(:empty) {
    margin-top: var(--e4);
  }
  .avis :global(.bandeau),
  .mot :global(.bandeau) {
    margin-bottom: 0;
  }
  .saisie {
    margin-top: var(--e5);
    border: 1px solid var(--line);
    border-radius: var(--r3);
    background: var(--white);
    overflow: hidden;
  }
  .tete {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--e3);
    flex-wrap: wrap;
    padding: var(--e4) var(--e5);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    font-size: 18px;
    font-weight: 600;
  }
  .date {
    display: flex;
    align-items: center;
    gap: var(--e3);
    color: var(--text2);
    font-size: 15px;
  }
  .date input {
    width: auto;
    height: 40px;
  }
  .pal {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 120px 110px 120px;
    align-items: center;
    gap: var(--e4);
    padding: var(--e3) var(--e5);
    border-bottom: 1px solid var(--line);
  }
  .titres {
    padding-block: var(--e2);
    font-size: 14px;
    color: var(--text2);
  }
  .nom {
    font-size: 17px;
    font-weight: 600;
  }
  .pal input {
    width: 100%;
    height: 46px;
    padding: 0 var(--e3);
    font-size: 18px;
    text-align: right;
  }
  .d {
    text-align: right;
    white-space: nowrap;
  }
  .prix {
    color: var(--text2);
  }
  .fort {
    font-weight: 600;
  }
  .mot {
    padding: var(--e3) var(--e5) 0;
  }
  .fin {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--e4);
    flex-wrap: wrap;
    padding: var(--e4) var(--e5);
  }
  .totaux {
    display: flex;
    align-items: baseline;
    gap: var(--e5);
    flex-wrap: wrap;
    font-size: 15px;
    color: var(--text2);
  }
  .totaux b {
    margin-left: 4px;
    font-size: 18px;
    font-weight: 600;
    color: var(--text);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--e3);
    flex-wrap: wrap;
  }
  .h-liste {
    margin: var(--e6) 0 var(--e3);
  }
  .defile {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 15px;
  }
  th,
  td {
    padding: 10px var(--e3);
    text-align: left;
    border-bottom: 1px solid var(--line);
  }
  th.d,
  td.d {
    text-align: right;
  }
  th:first-child,
  td:first-child {
    padding-left: 0;
  }
  thead th {
    font-size: 14px;
    font-weight: 600;
    color: var(--text2);
  }
  td:first-child a {
    white-space: nowrap;
  }
  .soc {
    display: block;
    font-size: 14px;
  }
  @media (max-width: 760px) {
    .titres {
      display: none;
    }
    .pal {
      grid-template-columns: minmax(0, 1fr) 96px;
      gap: var(--e1) var(--e3);
      padding-inline: var(--e4);
    }
    .pal .d {
      font-size: 15px;
    }
    .pal .prix {
      text-align: left;
    }
    .tete,
    .fin {
      padding-inline: var(--e4);
    }
    .actions,
    .actions .btn {
      width: 100%;
    }
  }
</style>
