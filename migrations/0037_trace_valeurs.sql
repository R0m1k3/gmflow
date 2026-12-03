-- Trace des valeurs : ce que le code a changé à la valeur lue d'une ligne (règle, champ, valeur
-- lue, valeur retenue). La première entrée d'un champ donne ce que le document disait.
alter table ligne_document add column if not exists ajustements jsonb not null default '[]';
