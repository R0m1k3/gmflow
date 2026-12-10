<script lang="ts">
  // « Préparer le mois » (RTMP) : une ligne par contrat actif, le CA TTC du mois repris d'Apiflow
  // (modifiable, source affichée), le calcul, puis un clic crée tous les brouillons. Un contrat déjà
  // facturé ce mois-là est signalé et ne se recrée pas.
  import { api, message } from '#lib/api.ts';
  import type { CalculRtmp, LigneMoisRtmp, MoisRtmp, RappelRtmp } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Chargement from '#lib/ui/Chargement.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import Icone from '#lib/ui/Icone.svelte';
  import Montant from '#lib/ui/Montant.svelte';
  import Vide from '#lib/ui/Vide.svelte';
  import { decaler, lireCa, texteCa } from './rtmpOutils.ts';

  let { urlFacture = (id: number) => `/facturation/factures?id=${id}` }: { urlFacture?: (id: number) => string } = $props();

  let vue = $state<MoisRtmp | null>(null);
  let rappel = $state<RappelRtmp | null>(null);
  let erreur = $state('');
  let enCours = $state(false);
  let creees = $state<number[]>([]);
  // Saisie par contrat : texte du CA, et ce qu'Apiflow proposait (pour noter la source).
  let saisies = $state<Record<number, string>>({});
  let calculs = $state<Record<number, CalculRtmp | null>>({});
  const minuteries: Record<number, ReturnType<typeof setTimeout>> = {};

  async function charger(mois?: string) {
    erreur = '';
    creees = [];
    vue = null;
    try {
      const v = await api.get<MoisRtmp>(`/api/facturation/rtmp/mois${mois ? `?mois=${mois}` : ''}`);
      saisies = {};
      calculs = {};
      for (const l of v.lignes) {
        saisies[l.contrat.id] = l.ca.valeur === null ? '' : texteCa(l.ca.valeur);
        calculs[l.contrat.id] = l.calcul;
      }
      vue = v;
    } catch (e) {
      erreur = message(e);
    }
  }
  async function chargerRappel() {
    try {
      rappel = await api.get<RappelRtmp | null>('/api/facturation/rtmp/rappel');
    } catch {
      rappel = null;
    }
  }
  $effect(() => {
    charger();
    chargerRappel();
    return () => Object.values(minuteries).forEach(clearTimeout);
  });

  function saisir(l: LigneMoisRtmp, texte: string) {
    const id = l.contrat.id;
    saisies[id] = texte;
    clearTimeout(minuteries[id]);
    const ca = lireCa(texte);
    if (ca === null) {
      calculs[id] = null;
      return;
    }
    minuteries[id] = setTimeout(async () => {
      try {
        const c = await api.post<CalculRtmp>('/api/facturation/rtmp/apercu', { contrat_id: id, ca_ttc: ca });
        if (lireCa(saisies[id]) === ca) calculs[id] = c;
      } catch {
        calculs[id] = null;
      }
    }, 250);
  }

  let aFaire = $derived(vue?.lignes.filter((l) => !l.deja) ?? []);
  let valide = $derived(aFaire.length > 0 && aFaire.every((l) => (lireCa(saisies[l.contrat.id] ?? '') ?? 0) > 0));

  async function creer() {
    if (!vue || !valide) return;
    erreur = '';
    enCours = true;
    try {
      const r = await api.post<{ factures: number[] }>('/api/facturation/rtmp/preparer', {
        mois: vue.mois,
        contrats: aFaire.map((l) => ({
          contrat_id: l.contrat.id,
          ca_ttc: lireCa(saisies[l.contrat.id]),
          ca_apiflow: l.ca.valeur
        }))
      });
      creees = r.factures;
      await Promise.all([charger(vue.mois).then(() => (creees = r.factures)), chargerRappel()]);
    } catch (e) {
      erreur = message(e);
    } finally {
      enCours = false;
    }
  }

  function source(l: LigneMoisRtmp): string {
    const saisie = lireCa(saisies[l.contrat.id] ?? '');
    if (l.ca.valeur !== null && saisie === l.ca.valeur) return `Apiflow, site ${l.ca.site}`;
    if (l.ca.valeur !== null) return 'saisi (Apiflow donnait un autre CA)';
    return 'saisi';
  }
</script>

<div class="page etroite">
  <div class="page-h">
    <h1>Préparer le mois</h1>
    {#if vue}
      <span class="sp"></span>
      <div class="mois" role="group" aria-label="Mois à facturer">
        <button type="button" class="btn sm fantome" aria-label="Mois précédent" onclick={() => charger(decaler(vue!.mois, -1))}>
          <Icone nom="gauche" />
        </button>
        <span class="mois-nom">{vue.libelle}</span>
        <button type="button" class="btn sm fantome" aria-label="Mois suivant" onclick={() => charger(decaler(vue!.mois, 1))}>
          <Icone nom="droite" />
        </button>
      </div>
    {/if}
  </div>
  <p class="lead">
    RTMP, rémunération du mandat de présidence : le CA TTC du mois est repris d’Apiflow (le logiciel du magasin). Vérifiez-le,
    corrigez-le si besoin, puis GMFlow crée un brouillon par société. Rien n’est émis ni envoyé.
  </p>

  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if rappel && vue && rappel.mois === vue.mois && creees.length === 0}
    <Bandeau ton="attention" titre={`La RTMP de ${rappel.libelle} est à préparer.`}>
      Reste à facturer : {rappel.clients.join(', ')}.
    </Bandeau>
  {/if}
  {#if creees.length > 0}
    <Bandeau ton="ok" role="status" titre={creees.length > 1 ? `${creees.length} brouillons créés.` : 'Brouillon créé.'}>
      {#each creees as id, i (id)}{i > 0 ? ', ' : ''}<a href={urlFacture(id)}>ouvrir le brouillon {i + 1}</a>{/each}.
    </Bandeau>
  {/if}

  {#if !vue}
    {#if !erreur}<Chargement />{/if}
  {:else if vue.lignes.length === 0}
    <Vide titre="Aucun contrat RTMP actif" texte="Ajoutez un contrat par société cliente pour préparer le mois.">
      <a class="btn" href="/reglages/facturation">Contrats RTMP</a>
    </Vide>
  {:else}
    <div class="liste">
      {#each vue.lignes as l (l.contrat.id)}
        {@const id = l.contrat.id}
        <section class="contrat" aria-label={l.contrat.client}>
          <div class="tete">
            <h2>{l.contrat.client}</h2>
            <span class="de">facturé par {l.contrat.societe}</span>
            <span class="sp"></span>
            {#if l.deja}
              <Etiquette ton="ok">
                <Icone nom="coche" />{l.deja.numero ? `Facturé ${l.deja.numero}` : 'Brouillon créé'}
              </Etiquette>
              <a class="lien-a" href={urlFacture(l.deja.facture_id)}>Ouvrir</a>
            {/if}
          </div>
          {#if !l.deja}
            <div class="corps">
              <label class="ca">
                <span class="lib">CA TTC de {vue.libelle}</span>
                <span class="saisie">
                  <input
                    class="num"
                    inputmode="decimal"
                    autocomplete="off"
                    value={saisies[id]}
                    oninput={(e) => saisir(l, e.currentTarget.value)}
                    aria-describedby={`src-${id}`}
                  />
                  <span class="unite">€</span>
                </span>
              </label>
              <div class="calc" aria-live="polite">
                {#if calculs[id]}
                  {@const c = calculs[id]}
                  <span class="k">× {l.contrat.taux.toString().replace('.', ',')} %</span>
                  <span class="k">HT <Montant valeur={c.ht} /></span>
                  <span class="k">TVA <Montant valeur={c.tva} /></span>
                  <span class="k fort">TTC <Montant valeur={c.ttc} /></span>
                {:else}
                  <span class="k">Saisir le CA pour voir le calcul</span>
                {/if}
              </div>
            </div>
            <div class="source" id={`src-${id}`}>
              {#if l.ca.erreur}
                <span class="flag w">Apiflow : {l.ca.erreur}</span>
              {:else}
                Source : {source(l)}
              {/if}
            </div>
          {/if}
        </section>
      {/each}
    </div>

    <div class="pied">
      <button type="button" class="btn principal" class:en-cours={enCours} disabled={!valide || enCours} onclick={creer}>
        {aFaire.length > 1 ? `Créer les ${aFaire.length} brouillons` : 'Créer le brouillon'}
      </button>
      <a class="lien-a" href="/reglages/facturation">Contrats RTMP</a>
      {#if aFaire.length === 0}<span class="note">Tout est déjà facturé pour ce mois.</span>{/if}
    </div>
  {/if}
</div>

<style>
  .sp {
    flex: 1;
  }
  .mois {
    display: flex;
    align-items: center;
    gap: var(--e1);
  }
  .mois-nom {
    min-width: 9ch;
    text-align: center;
    font-weight: 600;
    text-transform: capitalize;
  }
  .liste {
    margin-top: var(--e5);
    border-top: 1px solid var(--line);
  }
  .contrat {
    padding: var(--e5) 0;
    border-bottom: 1px solid var(--line);
  }
  .tete {
    display: flex;
    align-items: baseline;
    gap: var(--e3);
    flex-wrap: wrap;
  }
  .tete h2 {
    font-size: 18px;
  }
  .de {
    color: var(--text2);
    font-size: 15px;
  }
  .corps {
    display: flex;
    align-items: flex-end;
    gap: var(--e6);
    flex-wrap: wrap;
    margin-top: var(--e3);
  }
  .ca {
    display: flex;
    flex-direction: column;
    gap: var(--e1);
  }
  .lib {
    font-size: 14px;
    color: var(--text2);
  }
  .saisie {
    display: flex;
    align-items: center;
    gap: var(--e2);
  }
  .saisie input {
    width: 14ch;
    min-height: 44px;
    padding: 0 var(--e3);
    font-size: 18px;
    text-align: right;
    border: 1px solid var(--line-strong, var(--line));
    border-radius: var(--r2);
    background: var(--white);
    color: var(--text);
  }
  .unite {
    color: var(--text2);
  }
  .calc {
    display: flex;
    gap: var(--e4);
    flex-wrap: wrap;
    align-items: baseline;
    min-height: 44px;
    padding-bottom: var(--e2);
    color: var(--text2);
  }
  .k.fort {
    color: var(--text);
    font-weight: 600;
  }
  .source {
    margin-top: var(--e2);
    font-size: 14px;
    color: var(--text2);
  }
  .pied {
    display: flex;
    align-items: center;
    gap: var(--e5);
    margin-top: var(--e6);
    flex-wrap: wrap;
  }
  .note {
    color: var(--text2);
  }
</style>
