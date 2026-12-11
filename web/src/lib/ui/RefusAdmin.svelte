<script lang="ts">
  // Accès direct à une page réservée aux administrateurs (Facturation) : un refus clair.
</script>

<section class="refus" aria-labelledby="refus-adm">
  <h2 id="refus-adm">Réservé aux administrateurs</h2>
  <p>La facturation (factures émises, clients, numérotation) n’est ouverte qu’aux comptes administrateur.</p>
  <div class="actions"><a class="btn" href="/">Retour à l’accueil</a></div>
</section>

<style>
  .refus {
    display: flex;
    flex-direction: column;
    gap: var(--e4);
    max-width: 640px;
  }
  h2 {
    font-size: 22px;
    line-height: 1.3;
    font-weight: 500;
    margin: 0;
  }
  p {
    margin: 0;
    color: var(--text2);
    line-height: 1.45;
  }
</style>
