<script lang="ts">
  // Onglet « Coordonnées légales » d'une société qui émet : forme, capital, RCS, adresse, IBAN…
  import { api, message } from '#lib/api.ts';
  import { entreeDe } from '#lib/facturation.ts';
  import type { SocieteEmettrice } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Champ from '#lib/ui/Champ.svelte';

  let { societe, onchange }: { societe: SocieteEmettrice; onchange: () => Promise<void> } = $props();

  const lire = () => ({
    forme_juridique: societe.forme_juridique ?? '',
    capital: societe.capital === null ? '' : String(societe.capital).replace('.', ','),
    rcs: societe.rcs ?? '',
    adresse_emission: societe.adresse_emission ?? '',
    telephone: societe.telephone ?? '',
    courriel_facturation: societe.courriel_facturation ?? '',
    site_web: societe.site_web ?? '',
    iban: societe.iban ?? '',
    bic: societe.bic ?? '',
    holding: societe.holding
  });
  let f = $state(lire());
  let erreur = $state('');
  let info = $state('');
  let enCours = $state(false);

  async function enregistrer(e: SubmitEvent) {
    e.preventDefault();
    erreur = info = '';
    const capital = f.capital.trim() === '' ? null : Number(f.capital.replace(/[\s ]/g, '').replace(',', '.'));
    if (capital !== null && Number.isNaN(capital)) {
      erreur = 'Capital : un nombre est attendu.';
      return;
    }
    enCours = true;
    try {
      await api.put(
        `/api/facturation/societes/${societe.id}`,
        entreeDe(societe, {
          forme_juridique: f.forme_juridique,
          capital,
          rcs: f.rcs,
          adresse_emission: f.adresse_emission,
          telephone: f.telephone,
          courriel_facturation: f.courriel_facturation,
          site_web: f.site_web,
          iban: f.iban,
          bic: f.bic,
          holding: f.holding
        })
      );
      await onchange();
      f = lire();
      info = 'Coordonnées enregistrées.';
    } catch (x) {
      erreur = message(x);
    } finally {
      enCours = false;
    }
  }
</script>

<form onsubmit={enregistrer} class="fs-form">
  {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}
  {#if info}<Bandeau ton="ok" role="status">{info}</Bandeau>{/if}
  <p class="t2">
    {societe.raison_sociale}{societe.siret ? ` · SIRET ${societe.siret}` : ' · SIRET manquant'}{societe.tva ? ` · TVA ${societe.tva}` : ' · TVA manquante'}
    · <a href="/reglages/societes?modifier={societe.id}">Modifier dans Sociétés</a>
  </p>
  <div class="fs-grille">
    <Champ libelle="Forme juridique" bind:valeur={f.forme_juridique} placeholder="Société par actions simplifiée (SAS)" />
    <Champ libelle="Capital (€)" bind:valeur={f.capital} inputmode="decimal" mono />
    <Champ libelle="RCS" bind:valeur={f.rcs} placeholder="Nancy 429 844 004" />
    <Champ libelle="Adresse d’émission" type="textarea" bind:valeur={f.adresse_emission} aide="Imprimée en tête de la facture ; une seule adresse par société." />
    <Champ libelle="Téléphone" bind:valeur={f.telephone} />
    <Champ libelle="Courriel de facturation" type="email" bind:valeur={f.courriel_facturation} />
    <Champ libelle="Site web" bind:valeur={f.site_web} />
    <Champ libelle="IBAN" bind:valeur={f.iban} mono />
    <Champ libelle="BIC" bind:valeur={f.bic} mono />
  </div>
  <label class="case">
    <input type="checkbox" bind:checked={f.holding} />
    <span>Société holding<span class="aide">Rangée à part dans les listes ; émettrice par défaut des contrats RTMP.</span></span>
  </label>
  <div class="fs-pied"><button class="btn principal" class:en-cours={enCours} disabled={enCours}>Enregistrer</button></div>
</form>

<style>
  .fs-form {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
  }
  .fs-form p {
    margin: 0;
  }
  .fs-grille {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--e4) var(--e5);
  }
  .fs-pied {
    display: flex;
    gap: var(--e3);
  }
  @media (max-width: 760px) {
    .fs-grille {
      grid-template-columns: 1fr;
    }
  }
</style>
