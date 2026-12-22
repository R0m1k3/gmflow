-- Relances (0.27.0) : une facture jointe à un mail de relance est un rappel, pas une facture à
-- traiter. Ce que GMFlow en a conclu, pour ne pas reposer la question à chaque passage :
-- {"est": true|false, "par": "texte" | "claude" | "humain", "raison": "...", "le": "..."} ou
-- {"attente": "..."} tant que Claude n'a pas pu répondre. null : pas encore vérifiée.
-- `par = humain` : remise à contrôler à la main, plus jamais écartée comme relance.
alter table document add column relance jsonb null;
