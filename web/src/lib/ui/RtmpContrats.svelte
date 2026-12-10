<script lang="ts">
  // Contrats RTMP, une carte par société émettrice (Réglages > Facturation) : client facturé, taux
  // (1,2 % du CA TTC du mois), TVA, site Phénix du CA, échéance. Un contrat désactivé n'est plus
  // proposé dans « Préparer le mois ».
  import { api, message } from '#lib/api.ts';
  import type { ClientFacture, ContratRtmp, EntreeContratRtmp, SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Champ from '#lib/ui/Champ.svelte';
  import Chargement from '#lib/ui/Chargement.svelte';
  import Etiquette from '#lib/ui/Etiquette.svelte';
  import Vide from '#lib/ui/Vide.svelte';

  let contrats = $state<ContratRtmp[] | null>(null);
  let societes = $state<SocieteEmettrice[]>([]);
  let clients = $state<ClientFacture[]>([]);
  let erreur = $state('');
  let erreurForm = $state('');
  let enCours = $state(false);

  type Form = {
    id: number | null;
    societe_id: string;
    client_id: string;
    taux: string;
    taux_tva: string;
    code_site: string;
    base: string;
    echeance_jours: string;
    designation: string;
    reference: string;
    actif: boolean;
  };
  let form = $state<Form | null>(null);

  async function charger() {
    try {
      [contrats, societes, clients] = await Promise.all([
        api.get<ContratRtmp[]>('/api/facturation/rtmp/contrats'),
        api.get<SocieteEmettrice[]>('/api/facturation/societes'),
        api.get<ClientFacture[]>('/api/facturation/clients')
      ]);
    } catch (e) {
      erreur = message(e);
    }
  }
  $effect(() => {
    charger();
  });

  let emettrices = $derived(societes.filter((s) => s.emettrice && !s.archivee));
  let clientsActifs = $derived(clients.filter((c) => !c.archive));
  // Les sociétés « holding » et celles qui ont un contrat ; à défaut, toutes les émettrices.
  let parSociete = $derived.by(() => {
    const l = emettrices.map((s) => ({ societe: s, contrats: (contrats ?? []).filter((c) => c.societe_id === s.id) }));
    const utiles = l.filter((x) => x.societe.holding || x.contrats.length > 0);
    return utiles.length > 0 ? utiles : l;
  });

  const virgule = (n: number) => String(n).replace('.', ',');
  const nombre = (t: string) => Number(t.trim().replace(',', '.'));

  function ouvrir(c?: ContratRtmp, societeId?: number) {
    erreurForm = '';
    form = c
      ? {
          id: c.id,
          societe_id: String(c.societe_id),
          client_id: String(c.client_id),
          taux: virgule(c.taux),
          taux_tva: virgule(c.taux_tva),
          code_site: c.code_site ?? '',
          base: c.base,
          echeance_jours: String(c.echeance_jours),
          designation: c.designation,
          reference: c.reference,
          actif: c.actif
        }
      : {
          id: null,
          societe_id: String(societeId ?? ''),
          client_id: '',
          taux: '1,2',
          taux_tva: '20',
          code_site: '',
          base: 'ca_ttc',
          echeance_jours: '0',
          designation: 'RTMP - Rémunération au titre du mandat de présidence',
          reference: 'Protocole d’accord du 09 février 2024',
          actif: true
        };
  }

  async function enregistrer(e: SubmitEvent) {
    e.preventDefault();
    if (!form) return;
    erreurForm = '';
    const taux = nombre(form.taux);
    const tva = nombre(form.taux_tva);
    if (!form.client_id) return void (erreurForm = 'Choisir le client facturé.');
    if (!Number.isFinite(taux) || !Number.isFinite(tva)) return void (erreurForm = 'Taux illisible : un nombre est attendu.');
    const corps: EntreeContratRtmp = {
      societe_id: Number(form.societe_id),
      client_id: Number(form.client_id),
      taux,
      taux_tva: tva,
      code_site: form.code_site.trim() || null,
      base: form.base,
      echeance_jours: Math.trunc(Number(form.echeance_jours) || 0),
      designation: form.designation.trim() || null,
      reference: form.reference.trim() || null,
      actif: form.actif
    };
    enCours = true;
    try {
      if (form.id === null) await api.post('/api/facturation/rtmp/contrats', corps);
      else await api.put(`/api/facturation/rtmp/contrats/${form.id}`, corps);
      form = null;
      await charger();
    } catch (err) {
      erreurForm = message(err);
    } finally {
      enCours = false;
    }
  }

  async function basculer(c: ContratRtmp) {
    erreur = '';
    try {
      await api.put(`/api/facturation/rtmp/contrats/${c.id}`, {
        societe_id: c.societe_id,
        client_id: c.client_id,
        taux: c.taux,
        taux_tva: c.taux_tva,
        code_site: c.code_site,
        echeance_jours: c.echeance_jours,
        actif: !c.actif
      } satisfies EntreeContratRtmp);
      await charger();
    } catch (e) {
      erreur = message(e);
    }
  }
</script>

<section class="sujet" id="contrats-rtmp">
  <div class="sujet-h"><h2>Contrats RTMP</h2></div>
  <p class="lead">
    Chaque mois, la société émettrice facture son client d’un pourcentage du CA TTC du mois (protocole du 9 février 2024 :
    1,2 %, TVA 20 %). Le CA est lu dans Apiflow avec le site Phénix du client.
  </p>
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}

  {#if !contrats}
    {#if !erreur}<Chargement compact />{/if}
  {:else if emettrices.length === 0}
    <Vide compact titre="Aucune société émettrice" texte="Cochez « société émettrice » sur MS CONSULTANTS dans Réglages > Facturation." />
  {:else}
    {#each parSociete as { societe, contrats: liste } (societe.id)}
      <div class="carte-r">
        <div class="rang tete">
          <div class="g">
            <span class="t">{societe.raison_sociale}</span>
            {#if societe.holding}<span class="s">société holding</span>{/if}
          </div>
          <div class="d">
            <button type="button" class="btn sm" onclick={() => ouvrir(undefined, societe.id)}>Ajouter un contrat</button>
          </div>
        </div>
        {#each liste as c (c.id)}
          <div class="rang" class:inactif={!c.actif}>
            <div class="g">
              <span class="t">{c.client}</span>
              <span class="s">
                <span class="num">{virgule(c.taux)} %</span> du CA TTC, TVA <span class="num">{virgule(c.taux_tva)} %</span>, site
                <span class="num">{c.site_effectif ?? 'à régler'}</span>{c.code_site ? '' : c.site_effectif ? ' (celui du client)' : ''},
                {c.echeance_jours === 0 ? 'à réception' : `${c.echeance_jours} jours`}{c.base === 'ca_ttc_brut' ? ', CA brut des retours' : ''}
              </span>
            </div>
            <div class="d">
              {#if !c.actif}<Etiquette ton="neutre">Désactivé</Etiquette>{/if}
              <button type="button" class="lien-a" onclick={() => ouvrir(c)}>Modifier</button>
              <button type="button" class="lien-a" onclick={() => basculer(c)}>{c.actif ? 'Désactiver' : 'Réactiver'}</button>
            </div>
          </div>
        {:else}
          <div class="rang"><span class="s">Aucun contrat</span></div>
        {/each}
      </div>
    {/each}
  {/if}

  {#if form}
    <form class="edition" onsubmit={enregistrer}>
      <h3>{form.id === null ? 'Nouveau contrat' : 'Modifier le contrat'}</h3>
      {#if erreurForm}<Bandeau ton="erreur">{erreurForm}</Bandeau>{/if}
      <div class="formulaire">
        <Champ
          libelle="Société émettrice"
          type="select"
          bind:valeur={form.societe_id}
          options={emettrices.map((s) => ({ valeur: String(s.id), libelle: s.raison_sociale }))}
        />
        <Champ
          libelle="Client facturé"
          type="select"
          bind:valeur={form.client_id}
          options={[{ valeur: '', libelle: 'Choisir…' }, ...clientsActifs.map((c) => ({ valeur: String(c.id), libelle: c.raison_sociale }))]}
          aide="Un client par société facturée (Réglages > Facturation)."
        />
        <Champ libelle="Taux (% du CA TTC)" bind:valeur={form.taux} inputmode="decimal" mono requis />
        <Champ libelle="TVA (%)" bind:valeur={form.taux_tva} inputmode="decimal" mono requis />
        <Champ
          libelle="Site Phénix"
          bind:valeur={form.code_site}
          mono
          placeholder="celui du client"
          aide="Code du site pour le CA d’Apiflow (par exemple 292). Vide : le site réglé sur la société cliente."
        />
        <Champ
          libelle="CA pris"
          type="select"
          bind:valeur={form.base}
          options={[
            { valeur: 'ca_ttc', libelle: 'Net des retours' },
            { valeur: 'ca_ttc_brut', libelle: 'Brut des retours' }
          ]}
        />
        <Champ libelle="Échéance (jours, 0 = à réception)" bind:valeur={form.echeance_jours} inputmode="numeric" mono />
        <div class="plein"><Champ libelle="Désignation de la ligne" bind:valeur={form.designation} /></div>
        <div class="plein"><Champ libelle="Référence du contrat" bind:valeur={form.reference} /></div>
        <label class="case plein"><input type="checkbox" bind:checked={form.actif} /> Contrat actif</label>
      </div>
      <div class="form-f">
        <button class="btn principal" class:en-cours={enCours} disabled={enCours}>Enregistrer</button>
        <button type="button" class="btn fantome" onclick={() => (form = null)}>Annuler</button>
      </div>
    </form>
  {/if}
</section>

<style>
  .inactif .t {
    color: var(--text2);
  }
</style>
