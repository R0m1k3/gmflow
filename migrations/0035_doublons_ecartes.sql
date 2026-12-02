-- Un doublon écarté devient une pièce écartée comme les autres (`etat = 'ignore'`) : il quitte
-- toutes les listes (« Toutes », « Doublons », fiche fournisseur, rapprochement) et ne se voit
-- plus que dans l'onglet « Écartées ». Avant, il restait lu, statut `doublon`, marqué vérifié.
-- « Remettre à contrôler » lui rend l'état noté dans `ecartement.avant` (lu, statut `doublon`).
update document d
   set etat = 'ignore', statut_depot = null, controles = '[]'
 where d.etat = 'lu' and d.statut_depot = 'doublon' and d.verifie_le is not null
   and (d.ecartement is not null
        or exists (select 1 from journal j
                   where j.action = 'doublon_ecarte' and j.objet_type = 'document'
                     and j.objet_id = d.id::text));
