<script lang="ts">
  // Ajouter un portail fournisseur (EasyRé@ pour JJA) : identifiants et société, puis la fiche
  // essaie la connexion d'office et liste les magasins du compte à cocher.
  // Un compte qui couvre deux sociétés s'ajoute deux fois (une fois par société).
  import { goto } from '$app/navigation';
  import { api, message } from '#lib/api.ts';
  import { garderAvantDeQuitter } from '#lib/modifications.svelte.ts';
  import { session } from '#lib/session.svelte.ts';
  import type { Boite, EntreeBoite, Societe } from '#lib/types.ts';
  import Bandeau from '#lib/ui/Bandeau.svelte';
  import Champ from '#lib/ui/Champ.svelte';
  import Icone from '#lib/ui/Icone.svelte';
  import Refus from '../../Refus.svelte';

  let admin = $derived(session.moi?.role === 'admin');

  let societes = $state<Societe[]>([]);
  let erreur = $state('');
  $effect(() => {
    if (!admin) return;
    api
      .get<Societe[]>('/api/admin/societes')
      .then((l) => {
        societes = l.filter((s) => !s.archivee);
        if (societes.length === 1 && !f.societe_id) f.societe_id = String(societes[0].id);
      })
      .catch((e) => (erreur = message(e)));
  });

  let f = $state({ libelle: 'JJA (EasyRé@)', societe_id: '', identifiant: '', mot_de_passe: '', reprise_mois: '0' });
  let creee = false;
  garderAvantDeQuitter(() => !creee && (f.identifiant.trim() !== '' || f.mot_de_passe !== ''));
  let options = $derived(societes.map((s) => ({ valeur: String(s.id), libelle: s.raison_sociale })));
  let enCours = $state(false);

  async function creer(e: SubmitEvent) {
    e.preventDefault();
    erreur = '';
    enCours = true;
    try {
      const b = await api.post<Boite>('/api/admin/boites', {
        portail: 'easyrea',
        societe_id: Number(f.societe_id),
        libelle: f.libelle.trim(),
        serveur: '',
        identifiant: f.identifiant.trim(),
        mot_de_passe: f.mot_de_passe,
        dossiers: [],
        reprise_mois: Number(f.reprise_mois) || 0
      } satisfies EntreeBoite);
      creee = true;
      await goto(`/reglages/boites/${b.id}?essai`);
    } catch (x) {
      erreur = message(x);
    }
    enCours = false;
  }
</script>

<svelte:head><title>Ajouter un portail fournisseur · GMFlow</title></svelte:head>

{#if admin}
  <div class="page etroite">
    <a class="retour" href="/reglages/boites"><Icone nom="gauche" />Réglages</a>
    <div class="page-h">
      <h1>Ajouter un portail fournisseur</h1>
    </div>
    <p class="lead">
      Pour un fournisseur qui dépose ses factures, avoirs et BL sur son site au lieu de les envoyer par mail. GMFlow s’y connecte toutes
      les 30 minutes et lit chaque nouvelle pièce comme un mail reçu.
    </p>

    {#if erreur}<Bandeau ton="erreur">{erreur}</Bandeau>{/if}

    <form onsubmit={creer}>
      <div class="formulaire">
        <div class="champ plein">
          <span class="etiq">Portail</span>
          <span class="valeur">EasyRé@ (JJA) · easyrea.com</span>
        </div>
        <Champ libelle="Société" type="select" options={options} bind:valeur={f.societe_id} requis aide="Si le compte couvre deux sociétés, ajoutez le portail une fois pour chacune." />
        <Champ libelle="Nom du portail" bind:valeur={f.libelle} requis aide="Tel qu’il apparaît dans GMFlow." />
        <Champ libelle="Identifiant EasyRé@" bind:valeur={f.identifiant} requis autocomplete="off" />
        <Champ libelle="Mot de passe" type="password" bind:valeur={f.mot_de_passe} requis autocomplete="new-password" />
        <Champ
          libelle="Historique à relever (mois)"
          bind:valeur={f.reprise_mois}
          mono
          inputmode="numeric"
          aide="Compté depuis le 1er du mois en cours (0 : ce mois-ci)."
        />
      </div>
      <div class="form-f">
        <button class="btn principal" class:en-cours={enCours} disabled={enCours || !f.societe_id}>Continuer</button>
        <span class="petit t2">Étape suivante : essai de la connexion et choix du magasin.</span>
      </div>
    </form>
  </div>
{:else if session.moi}
  <div class="page etroite"><Refus /></div>
{/if}

<style>
  .retour {
    margin-bottom: var(--e2);
  }
  .page-h h1 {
    font-size: 22px;
    font-weight: 500;
  }
  .lead {
    margin: var(--e1) 0 var(--e5);
    max-width: 640px;
  }
  .champ {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .etiq {
    font-size: 14px;
    color: var(--text2);
  }
  .valeur {
    font-weight: 500;
  }
  .form-f {
    display: flex;
    gap: var(--e3);
    align-items: center;
    margin-top: var(--e5);
    flex-wrap: wrap;
  }
</style>
