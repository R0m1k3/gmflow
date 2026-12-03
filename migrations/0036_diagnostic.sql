-- API de diagnostic en lecture seule (chantier « fiabilité », lot 1).
-- Règle : une migration ne fait qu'ajouter (voir CLAUDE.md).

-- Clés de l'API de diagnostic (`/api/diagnostic/...`) : créées par un administrateur dans
-- Réglages > Avancé, montrées une seule fois, gardées sous forme d'empreinte SHA-256 (la clé
-- est un aléa de 256 bits : une empreinte simple suffit). Une clé a une date de fin et peut être
-- révoquée ; sans clé valable, l'API répond 401. Jamais effacées par la réinitialisation.
create table if not exists cle_diagnostic (
    id            bigint generated always as identity primary key,
    empreinte     bytea not null unique,
    -- Quatre derniers caractères, pour la reconnaître dans la liste.
    fin           text not null,
    cree_le       timestamptz not null default now(),
    cree_par      bigint null references utilisateur on delete set null,
    expire_le     timestamptz not null,
    revoquee_le   timestamptz null,
    dernier_usage timestamptz null,
    appels        bigint not null default 0
);

-- Chaque appel de l'API : quelle clé, quand, quelle route, depuis quelle adresse. À part du
-- journal des actions (une copie du corpus fait des centaines d'appels).
create table if not exists diagnostic_appel (
    id      bigint generated always as identity primary key,
    cle_id  bigint not null references cle_diagnostic on delete cascade,
    quand   timestamptz not null default now(),
    chemin  text not null,
    adresse text not null
);
create index if not exists diagnostic_appel_quand on diagnostic_appel (quand desc);

-- « Signaler un problème » : une note interne marquée, que l'API de diagnostic sait lister.
alter table note_interne add column if not exists signalement boolean not null default false;
create index if not exists note_interne_signalement on note_interne (document_id) where signalement;
