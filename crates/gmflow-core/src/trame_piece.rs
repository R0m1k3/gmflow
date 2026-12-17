//! Trame d'une pièce (BL ou facture) telle qu'elle sera téléchargée : lignes, lots, trame commune
//! à plusieurs BL, état de la recherche au magasin. Partagée par l'API (bloc « Export Phénix »)
//! et par le worker (contrôle de la trame par Claude, `controle_trame`) : les deux voient la même
//! trame, donc la même empreinte.

use serde::Serialize;
use sqlx::PgPool;
use time::OffsetDateTime;

use crate::articles_magasin;
use crate::controle_trame::Totaux;
use crate::export_phenix::{
    self, Alerte, Colonnes, Export, LigneBl, Ouverte, PieceTrame, ReglagesTrame,
};
use crate::lots::{self, Lot};
use crate::montant::Decimal;
use crate::serveur_api;

/// Un lot de la trame, avec la pièce d'où vient sa ligne.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LotPiece {
    #[serde(flatten)]
    pub lot: Lot,
    pub document_id: i64,
    /// N° du BL, pour une trame commune à plusieurs BL.
    pub numero: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TrameCommune {
    pub facture_id: i64,
    pub facture_numero: Option<String>,
    pub bl: Vec<BlTrame>,
    /// Les lignes de la facture sont réunies à celles des BL (prix, quantités facturées) ; sinon
    /// seulement les lignes des BL (facture pas encore lue, ou plusieurs BL).
    pub facture_reunie: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BlTrame {
    pub id: i64,
    pub numero: Option<String>,
    /// Lu, et recherche au magasin faite sans erreur (ou pas de serveur).
    pub pret: bool,
}

/// Tout ce qu'il faut savoir de la trame d'une pièce.
pub struct TramePiece {
    /// « BL » ou « facture ».
    pub piece: &'static str,
    pub numero: Option<String>,
    pub fournisseur: Option<String>,
    pub lignes: Vec<LigneBl>,
    pub colonnes: Colonnes,
    /// « TauxTva » rempli avec le taux lu sur la pièce (`fournisseur.tva_trame`).
    pub tva: bool,
    pub code: Option<String>,
    /// Pièce trop longue pour être lue en entier.
    pub tronque: bool,
    /// Serveur du magasin configuré.
    pub serveur: bool,
    pub en_cours: bool,
    pub verifie_le: Option<OffsetDateTime>,
    pub erreur: Option<String>,
    /// Recherche au magasin faite sans erreur (ou pas de serveur).
    pub pret: bool,
    /// Trame telle qu'elle sera téléchargée (celle des BL de la facture, ou de la pièce seule).
    pub trame: Export,
    /// N° repris dans le nom du fichier de la trame : ceux des BL pour une trame commune.
    pub numero_trame: Option<String>,
    pub lots: Vec<LotPiece>,
    pub commune: Option<TrameCommune>,
    pub lots_a_decider: usize,
    /// Tous les BL de la trame commune lus et cherchés (ou la pièce seule cherchée), chaque lot
    /// décidé.
    pub trame_prete: bool,
    /// Totaux de la pièce (ou de ses BL) pour contrôler le total de la trame.
    pub totaux: Totaux,
    /// Document qui porte le contrôle de la trame : la facture d'une trame commune, sinon la
    /// pièce.
    pub controle_id: i64,
    /// Pièces dont le texte nourrit la relecture par Claude : (id, n°).
    pub sources: Vec<(i64, Option<String>)>,
}

/// Recherche au magasin faite sans erreur (ou pas de serveur du magasin).
pub fn recherche_faite(
    serveur: bool,
    demande: Option<OffsetDateTime>,
    verifie: Option<OffsetDateTime>,
    erreur: Option<&str>,
) -> bool {
    let en_cours = demande.is_some_and(|dem| verifie.is_none_or(|v| v < dem));
    !serveur || (!en_cours && verifie.is_some() && erreur.is_none())
}

struct BlCommun {
    id: i64,
    numero: Option<String>,
    ht: Option<Decimal>,
    remise: Option<Decimal>,
    annexes: Option<Decimal>,
}

/// Facture réunie aux BL de la trame commune.
struct FactureReunie {
    piece: PieceTrame,
    id: i64,
    /// Recherche au magasin faite.
    cherchee: bool,
    totaux: Totaux,
}

struct Commune {
    commune: TrameCommune,
    pieces: Vec<PieceTrame>,
    tronques: Vec<bool>,
    bruts: Vec<BlCommun>,
    facture: Option<FactureReunie>,
}

/// BL de la trame commune : ceux de la facture (la pièce elle-même, ou celle du BL). La trame
/// réunit les BL et la facture quand celle-ci a ses lignes lues (même avec un seul BL) ; sinon
/// il en faut au moins deux. Un BL lié à plusieurs factures suit celle qui a le plus de BL.
async fn trame_commune(
    pool: &PgPool,
    id: i64,
    facture: bool,
    serveur: bool,
) -> anyhow::Result<Option<Commune>> {
    let bl = sqlx::query!(
        r#"with f as (
               select $1::bigint as id where $2
               union all
               (select r.facture_id from rapprochement r
                join document fd on fd.id = r.facture_id
                where not $2 and r.bl_id = $1 and not r.rejete and fd.etat <> 'ignore'
                order by (select count(*) from rapprochement x
                          where x.facture_id = r.facture_id and not x.rejete) desc,
                         r.facture_id
                limit 1)
           )
           select f.id as "facture_id!", fd.numero as facture_numero, b.id, b.numero, b.etat,
                  b.magasin_demande_le, b.magasin_verifie_le, b.magasin_erreur,
                  b.montant_ht, b.remise_ht, b.annexes_ht,
                  fd.magasin_demande_le as facture_demande_le,
                  fd.magasin_verifie_le as facture_verifie_le,
                  fd.magasin_erreur as facture_erreur,
                  fd.montant_ht as facture_ht, fd.remise_ht as facture_remise_ht,
                  fd.remise_taux as facture_remise_taux, fd.annexes_ht as facture_annexes_ht,
                  coalesce((fd.confiance->>'lignes_tronquees')::boolean, false) as "facture_tronque!",
                  coalesce((b.confiance->>'lignes_tronquees')::boolean, false) as "tronque!"
           from f join document fd on fd.id = f.id
           join rapprochement r on r.facture_id = f.id and not r.rejete
           join document b on b.id = r.bl_id
           where b.type = 'bl' and b.etat <> 'ignore'
           order by b.date_document nulls last, b.numero, b.id"#,
        id,
        facture
    )
    .fetch_all(pool)
    .await?;
    let Some(premier) = bl.first() else {
        return Ok(None);
    };
    let lignes_facture = export_phenix::lignes(pool, premier.facture_id).await?;
    let reunie = !lignes_facture.is_empty();
    if bl.len() < 2 && !reunie {
        return Ok(None);
    }
    let mut pieces = Vec::new();
    let mut tronques = Vec::new();
    let mut liste = Vec::new();
    let mut bruts = Vec::new();
    for b in &bl {
        pieces.push(PieceTrame {
            numero: b.numero.clone(),
            lignes: export_phenix::lignes(pool, b.id).await?,
        });
        tronques.push(b.tronque);
        liste.push(BlTrame {
            id: b.id,
            numero: b.numero.clone(),
            pret: b.etat == "lu"
                && recherche_faite(
                    serveur,
                    b.magasin_demande_le,
                    b.magasin_verifie_le,
                    b.magasin_erreur.as_deref(),
                ),
        });
        bruts.push(BlCommun {
            id: b.id,
            numero: b.numero.clone(),
            ht: b.montant_ht,
            remise: b.remise_ht,
            annexes: b.annexes_ht,
        });
    }
    let commune = TrameCommune {
        facture_id: premier.facture_id,
        facture_numero: premier.facture_numero.clone(),
        bl: liste,
        facture_reunie: reunie,
    };
    let facture = reunie.then(|| FactureReunie {
        piece: PieceTrame {
            numero: premier.facture_numero.clone(),
            lignes: lignes_facture,
        },
        id: premier.facture_id,
        cherchee: recherche_faite(
            serveur,
            premier.facture_demande_le,
            premier.facture_verifie_le,
            premier.facture_erreur.as_deref(),
        ),
        totaux: Totaux {
            ht: premier.facture_ht,
            remise_ht: premier.facture_remise_ht,
            remise_taux: premier.facture_remise_taux,
            annexes_ht: premier.facture_annexes_ht,
            tronque: premier.facture_tronque,
        },
    });
    Ok(Some(Commune {
        commune,
        pieces,
        tronques,
        bruts,
        facture,
    }))
}

fn trop_long(p: &str) -> Alerte {
    Alerte {
        rang: None,
        article: None,
        message: format!(
            "{p} trop long pour être lu en entier : des articles manquent dans les fichiers, à compléter dans Phénix"
        ),
    }
}

/// Texte d'alerte « pièce trop longue » (matrice).
pub fn alerte_trop_long(piece: &str) -> Alerte {
    trop_long(piece)
}

/// Trame de la pièce `id`. `None` : ni BL ni facture (ou pièce inconnue).
pub async fn trame_de_la_piece(pool: &PgPool, id: i64) -> anyhow::Result<Option<TramePiece>> {
    let Some(d) = sqlx::query!(
        r#"select d.type, d.numero, coalesce(f.nom, d.fournisseur_nom) as fournisseur,
                  d.magasin_demande_le, d.magasin_verifie_le, d.magasin_erreur,
                  coalesce(f.colonnes_export, g.colonnes_export) as colonnes,
                  (coalesce(f.tva_trame, false) or coalesce(g.tva_trame, false)) as "tva!",
                  d.montant_ht, d.remise_ht, d.remise_taux, d.annexes_ht,
                  coalesce((d.confiance->>'lignes_tronquees')::boolean, false) as "tronque!"
           from document d left join fournisseur f on f.id = d.fournisseur_id
           left join fournisseur g on g.id = f.groupe_id
           where d.id = $1"#,
        id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let piece = match d.r#type.as_deref() {
        Some("bl") => "BL",
        Some("facture") => "facture",
        _ => return Ok(None),
    };
    let serveur = crate::parametre::lire(pool, serveur_api::CLE)
        .await?
        .is_some();
    let lignes = export_phenix::lignes(pool, id).await?;
    let code = articles_magasin::codes_du_document(pool, id)
        .await?
        .into_iter()
        .next();
    let en_cours = d
        .magasin_demande_le
        .is_some_and(|dem| d.magasin_verifie_le.is_none_or(|v| v < dem));
    let pret = recherche_faite(
        serveur,
        d.magasin_demande_le,
        d.magasin_verifie_le,
        d.magasin_erreur.as_deref(),
    );
    let colonnes = Colonnes::depuis(d.colonnes.as_deref());
    let reglages = ReglagesTrame {
        colonnes,
        tva: d.tva,
    };
    let commune = trame_commune(pool, id, piece == "facture", serveur).await?;
    let (t, commune, trame_prete, numero_trame, lots_trame, totaux, controle_id, sources) =
        match commune {
            Some(Commune {
                commune: c,
                pieces,
                tronques,
                bruts,
                facture,
            }) => {
                let courant = c.bl.iter().position(|b| b.id == id);
                let reunion = facture
                    .as_ref()
                    .map(|f| export_phenix::reunir(&pieces, &f.piece));
                let toutes: Vec<LigneBl> = match &reunion {
                    Some(r) => r.lignes.clone(),
                    None => pieces.iter().flat_map(|p| p.lignes.clone()).collect(),
                };
                let lots_trame: Vec<LotPiece> = lots::analyser(&toutes)
                    .into_iter()
                    .map(|lot| {
                        let k = pieces
                            .iter()
                            .position(|p| p.lignes.iter().any(|l| l.id == lot.ligne_id));
                        let (document_id, numero) = match (k, &facture) {
                            (Some(k), _) => (c.bl[k].id, c.bl[k].numero.clone()),
                            (None, Some(f)) => (f.id, f.piece.numero.clone()),
                            (None, None) => (id, d.numero.clone()),
                        };
                        LotPiece {
                            lot,
                            document_id,
                            numero,
                        }
                    })
                    .collect();
                let mut t = match &facture {
                    Some(f) => {
                        let ouverte = match courant {
                            Some(i) => Ouverte::Bl(i),
                            None if piece == "facture" => Ouverte::Facture,
                            None => Ouverte::Aucune,
                        };
                        export_phenix::trame_reunie(
                            &pieces,
                            &f.piece,
                            ouverte,
                            code.as_deref(),
                            reglages,
                        )
                    }
                    None => {
                        export_phenix::trame_commune(&pieces, courant, code.as_deref(), reglages)
                    }
                };
                for (i, b) in c.bl.iter().enumerate().rev() {
                    if tronques[i] {
                        let p = match &b.numero {
                            Some(n) if Some(i) != courant => format!("BL {}", n.trim()),
                            _ => "BL".to_string(),
                        };
                        t.alertes.insert(0, trop_long(&p));
                    }
                }
                // Les lignes de la facture seule ne sont connues du magasin qu'une fois la
                // facture cherchée.
                let facture_cherchee = facture.as_ref().is_none_or(|f| f.cherchee);
                let prete = c.bl.iter().all(|b| b.pret) && facture_cherchee;
                // Un seul BL (avec sa facture) : le fichier porte le n° de la pièce ouverte.
                let numero = if c.bl.len() < 2 {
                    d.numero.clone()
                } else {
                    let numeros: Vec<&str> =
                        c.bl.iter()
                            .filter_map(|b| b.numero.as_deref().map(str::trim))
                            .filter(|n| !n.is_empty())
                            .collect();
                    (!numeros.is_empty()).then(|| numeros.join(" + "))
                };
                let mut sources: Vec<(i64, Option<String>)> =
                    bruts.iter().map(|b| (b.id, b.numero.clone())).collect();
                let totaux = match facture {
                    // Trame réunie : prix et quantités de la facture, donc ses totaux.
                    Some(f) => {
                        sources.push((f.id, f.piece.numero));
                        f.totaux
                    }
                    None => {
                        // Totaux des BL : seulement quand chacun a le sien.
                        let somme = |f: fn(&BlCommun) -> Option<Decimal>| -> Option<Decimal> {
                            bruts.iter().map(f).sum::<Option<Decimal>>()
                        };
                        Totaux {
                            ht: somme(|b| b.ht),
                            remise_ht: bruts.iter().filter_map(|b| b.remise).reduce(|a, b| a + b),
                            remise_taux: None,
                            annexes_ht: bruts.iter().filter_map(|b| b.annexes).reduce(|a, b| a + b),
                            tronque: tronques.iter().any(|t| *t),
                        }
                    }
                };
                let controle_id = c.facture_id;
                (
                    t,
                    Some(c),
                    prete,
                    numero,
                    lots_trame,
                    totaux,
                    controle_id,
                    sources,
                )
            }
            None => {
                let mut t = export_phenix::trame(&lignes, code.as_deref(), reglages);
                if d.tronque {
                    t.alertes.insert(0, trop_long(piece));
                }
                let lots_trame = lots::analyser(&lignes)
                    .into_iter()
                    .map(|lot| LotPiece {
                        lot,
                        document_id: id,
                        numero: d.numero.clone(),
                    })
                    .collect();
                let totaux = Totaux {
                    ht: d.montant_ht,
                    remise_ht: d.remise_ht,
                    remise_taux: d.remise_taux,
                    annexes_ht: d.annexes_ht,
                    tronque: d.tronque,
                };
                (
                    t,
                    None,
                    pret,
                    d.numero.clone(),
                    lots_trame,
                    totaux,
                    id,
                    vec![(id, d.numero.clone())],
                )
            }
        };
    let lots_a_decider = lots_trame.iter().filter(|l| l.lot.a_decider()).count();
    Ok(Some(TramePiece {
        piece,
        numero: d.numero,
        fournisseur: d.fournisseur,
        lignes,
        colonnes,
        tva: reglages.tva,
        code,
        tronque: d.tronque,
        serveur,
        en_cours,
        verifie_le: d.magasin_verifie_le,
        erreur: d.magasin_erreur,
        pret,
        trame: t,
        numero_trame,
        lots: lots_trame,
        commune,
        lots_a_decider,
        trame_prete: trame_prete && lots_a_decider == 0,
        totaux,
        controle_id,
        sources,
    }))
}
