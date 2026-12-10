<script lang="ts">
  // Section « Envoi » de la fiche d'un client facturé : destinataires, copie, objet et texte du
  // mail (avec les variables {numero}, {mois}, {montant}…), et « Envoyer un essai » vers l'adresse
  // d'un administrateur. À poser dans la fiche client :
  //   <ClientEnvoi {client} onchange={recharger} />
  // Enregistre par PUT /api/facturation/clients/{id} (tous les champs du client sont renvoyés).
  import { api, message } from '#lib/api.ts';
  import { adresses, enAdresses, VARIABLES } from '#lib/facturationEnvoi.ts';
  import type { BoiteDEnvoiFacture, ClientFacture, EntreeClientFacture, SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from './Bandeau.svelte';
  import Champ from './Champ.svelte';
  import Chargement from './Chargement.svelte';

  let { client, onchange }: { client: ClientFacture; onchange?: () => void | Promise<void> } = $props();

  let f = $state({ courriels: '', copie: '', objet: '', corps: '' });
  let erreur = $state('');
  let erreurs = $state<Record<string, string>>({});
  let info = $state('');
  let enCours = $state(false);
  let societes = $state<SocieteEmettrice[] | null>(null);
  let boites = $state<BoiteDEnvoiFacture[]>([]);
  let essaiSociete = $state('');
  let essaiA = $state('');

  $effect(() => {
    f = {
      courriels: enAdresses(client.courriels),
      copie: enAdresses(client.copie),
      objet: client.modele_objet ?? '',
      corps: client.modele_corps ?? ''
    };
  });

  $effect(() => {
    Promise.all([
      api.get<SocieteEmettrice[]>('/api/facturation/societes'),
      api.get<BoiteDEnvoiFacture[]>('/api/facturation/boites'),
      api.get<{ alerte_destinataires: string[] }>('/api/admin/expedition').catch(() => null)
    ])
      .then(([s, b, e]) => {
        societes = s.filter((x) => x.emettrice && !x.archivee);
        boites = b;
        essaiSociete = String(societes[0]?.id ?? '');
        essaiA ||= e?.alerte_destinataires[0] ?? '';
      })
      .catch((e) => (erreur = message(e)));
  });

  /** Boîte qui enverrait les factures de la société : celle réglée, sinon la première avec SMTP. */
  function boiteDe(s: SocieteEmettrice): BoiteDEnvoiFacture | undefined {
    if (s.boite_envoi_id) return boites.find((b) => b.id === s.boite_envoi_id);
    return boites.find((b) => b.societe_id === s.id && b.active && b.smtp_ok);
  }

  async function enregistrer(e: SubmitEvent) {
    e.preventDefault();
    erreur = '';
    erreurs = {};
    info = '';
    enCours = true;
    const corps: EntreeClientFacture = {
      raison_sociale: client.raison_sociale,
      adresse: client.adresse,
      siret: client.siret,
      tva: client.tva,
      code_client: client.code_client,
      courriels: adresses(f.courriels),
      copie: adresses(f.copie),
      modele_objet: f.objet.trim() || null,
      modele_corps: f.corps.trim() || null,
      societe_id: client.societe_id,
      fournisseur_id: client.fournisseur_id,
      archive: client.archive
    };
    try {
      await api.put(`/api/facturation/clients/${client.id}`, corps);
      info = 'Réglages d’envoi enregistrés';
      await onchange?.();
    } catch (err) {
      const champ = (err as { champ?: string }).champ;
      if (champ) erreurs = { [champ]: message(err) };
      else erreur = message(err);
    } finally {
      enCours = false;
    }
  }

  async function essayer() {
    erreur = '';
    info = '';
    try {
      await api.post(`/api/facturation/clients/${client.id}/essai`, { a: essaiA.trim(), societe_id: Number(essaiSociete) });
      info = `Essai demandé : il part vers ${essaiA.trim()}, jamais vers ${client.raison_sociale}.`;
    } catch (err) {
      erreur = message(err);
    }
  }
</script>

<section class="sujet" id="envoi">
  <div class="sujet-h"><h2>Envoi</h2></div>
  <p class="lead">
    Les factures partent au clic, depuis la boîte mail de la société qui les émet, avec le PDF Factur-X joint.
  </p>
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}

  <form class="formulaire client-envoi" onsubmit={enregistrer}>
    <div class="plein">
      <Champ libelle="Destinataires" type="textarea" bind:valeur={f.courriels} erreur={erreurs.courriels} aide="Une adresse par ligne" />
    </div>
    <div class="plein">
      <Champ libelle="Copie" type="textarea" bind:valeur={f.copie} erreur={erreurs.copie} aide="Par exemple la compta de l’émetteur" />
    </div>
    <div class="plein">
      <Champ
        libelle="Objet"
        bind:valeur={f.objet}
        erreur={erreurs.modele_objet}
        placeholder="Facture {'{numero}'} - {'{societe}'}"
        aide="Vide : le modèle par défaut"
      />
    </div>
    <div class="plein">
      <Champ libelle="Texte du message" type="textarea" bind:valeur={f.corps} erreur={erreurs.modele_corps} aide="Vide : le modèle par défaut" />
    </div>
    <div class="plein variables">
      <span class="petit t2">Variables :</span>
      {#each VARIABLES as v (v.nom)}<code title={v.sens}>{'{' + v.nom + '}'}</code>{/each}
    </div>
    <div class="plein">
      <button type="submit" class="btn principal" class:en-cours={enCours} disabled={enCours}>Enregistrer</button>
    </div>
  </form>

  <h3 class="sous-titre">Boîte d’envoi et essai</h3>
  {#if !societes}
    {#if !erreur}<Chargement compact />{/if}
  {:else if !societes.length}
    <p class="muted">Aucune société n’émet encore de factures (Réglages > Facturation).</p>
  {:else}
    <div class="carte-r">
      {#each societes as s (s.id)}
        {@const b = boiteDe(s)}
        <div class="rang">
          <div class="g">
            <span class="t">{s.raison_sociale}</span>
            {#if b && b.smtp_ok}
              <span class="s">envoie depuis {b.adresse}</span>
            {:else if b}
              <span class="s">boîte {b.adresse} : SMTP non configuré (Administration > Boîtes)</span>
            {:else}
              <span class="s">aucune boîte avec SMTP : ses factures ne peuvent pas partir</span>
            {/if}
          </div>
        </div>
      {/each}
    </div>
    <div class="formulaire client-essai">
      <Champ
        libelle="Société qui envoie"
        type="select"
        bind:valeur={essaiSociete}
        options={societes.map((s) => ({ valeur: String(s.id), libelle: s.raison_sociale }))}
      />
      <Champ libelle="Adresse de l’essai" type="email" bind:valeur={essaiA} aide="Le message part ici seulement, avec la dernière facture émise à ce client" />
      <div class="plein">
        <button type="button" class="btn" disabled={!essaiA.trim() || !essaiSociete} onclick={essayer}>Envoyer un essai</button>
      </div>
    </div>
  {/if}
</section>

<style>
  .variables {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--e2);
  }
  .variables code {
    padding: 2px 6px;
    border-radius: var(--r1);
    background: var(--sunk);
    font-size: 14px;
  }
  .client-essai {
    margin-top: var(--e4);
  }
</style>
