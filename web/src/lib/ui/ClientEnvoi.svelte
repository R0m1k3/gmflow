<script lang="ts">
  // Boîte d'envoi de chaque société émettrice et « Envoyer un essai » d'un client facturé : le modèle
  // enregistré du client part vers l'adresse d'un administrateur, jamais vers le client. Les
  // destinataires, la copie et le modèle se règlent dans le formulaire du client (page Clients).
  //   <ClientEnvoi {client} />
  import { api, message } from '#lib/api.ts';
    import type { BoiteDEnvoiFacture, ClientFacture, SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from './Bandeau.svelte';
  import Champ from './Champ.svelte';
  import Chargement from './Chargement.svelte';

  let { client }: { client: ClientFacture } = $props();

  let erreur = $state('');
  let info = $state('');
  let societes = $state<SocieteEmettrice[] | null>(null);
  let boites = $state<BoiteDEnvoiFacture[]>([]);
  let essaiSociete = $state('');
  let essaiA = $state('');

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

<section class="sujet client-envoi" id="envoi">
  <div class="sujet-h"><h2>Envoi des factures</h2></div>
  <p class="lead">Les factures partent au clic, depuis la boîte mail de la société qui les émet, avec le PDF Factur-X joint.</p>
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}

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
  .client-essai {
    margin-top: var(--e4);
  }
</style>
