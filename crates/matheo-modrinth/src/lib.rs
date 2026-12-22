//! Le bilan de tes projets Modrinth : vues, téléchargements et revenus d'une journée ou de plusieurs.
//! Le suivi de leur validation par les modérateurs est dans `status.rs`.
//!
//! Une seule requête à l'API d'analytics de Modrinth (`POST /v3/analytics`) suffit.
//! Elle demande un token personnel avec les droits « Read analytics » et « Read payouts ».
//!
//! Comme `matheo-github`, cette crate ne connaît pas Telegram : elle renvoie un texte prêt à envoyer.
//! Les textes sont dans `messages.toml`, à la racine de cette crate.

mod status;

use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Days, NaiveDate, TimeZone, Utc};
use chrono_tz::Europe::Paris;
use matheo_messages::fill;
use serde::Deserialize;

pub use status::{InitSummary, ModrinthWatcher, StatusChange, WatcherSettings};

/// Les textes du bilan et du suivi, lus depuis `messages.toml` (à la racine de cette crate).
#[derive(Deserialize)]
struct Messages {
    report: String,
    revenue_unavailable: String,
    top_header: String,
    top_header_period: String,
    project: String,
    project_revenue: String,
    money: String,
    date: String,
    period: String,
    /// Exactement 7 noms (lundi en premier) : sinon le fichier est refusé au démarrage.
    weekdays: [String; 7],
    /// Exactement 12 noms (janvier en premier).
    months: [String; 12],
    thousands_separator: String,
    decimal_separator: String,
    status_approved: String,
    status_rejected: String,
    status_withheld: String,
    status_delay: String,
    duration_days: String,
    duration_hours: String,
}

static MESSAGES: LazyLock<Messages> =
    LazyLock::new(|| matheo_messages::load("matheo-modrinth", include_str!("../messages.toml")));

/// Vérifie que `messages.toml` est valide. À appeler au démarrage : le bot s'arrête
/// tout de suite avec une erreur claire plutôt qu'au premier bilan.
pub fn check_messages() {
    LazyLock::force(&MESSAGES);
}

/// Nombre de projets dans le classement quand MODRINTH_TOP_PROJECTS n'est pas précisé.
pub const DEFAULT_TOP_PROJECTS: usize = 3;

/// Ce qu'il faut pour lire tes statistiques, lu depuis le `.env`.
pub struct Settings {
    /// Token personnel Modrinth (commence par `mrp_`).
    pub token: String,
    /// Combien de projets afficher dans le classement (0 = pas de classement).
    pub top_projects: usize,
}

/// Lit tes statistiques sur Modrinth.
#[derive(Clone)]
pub struct ModrinthStats {
    client: reqwest::Client,
    token: String,
    top_projects: usize,
}

/// La réponse de `POST /v3/analytics` (seulement les champs utiles).
#[derive(Deserialize)]
struct AnalyticsResponse {
    /// Une tranche de temps par élément ; on n'en demande qu'une (la journée entière).
    metrics: Vec<Vec<Entry>>,
    /// Le nom des projets cités dans `metrics`.
    #[serde(default)]
    projects: HashMap<String, Project>,
}

/// Une mesure pour un projet : `{"source_project": "abc", "metric_kind": "views", "views": 12}`.
#[derive(Deserialize)]
struct Entry {
    source_project: String,
    #[serde(default)]
    views: Option<u64>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    revenue: Option<Amount>,
}

/// Modrinth envoie les montants tantôt en texte ("1.23"), tantôt en nombre (1.23).
#[derive(Deserialize)]
#[serde(untagged)]
enum Amount {
    Number(f64),
    Text(String),
}

impl Amount {
    fn value(&self) -> f64 {
        match self {
            Amount::Number(number) => *number,
            Amount::Text(text) => text.parse().unwrap_or(0.0),
        }
    }
}

#[derive(Deserialize)]
struct Project {
    name: String,
}

/// Les chiffres d'une journée pour un projet (ou pour tous).
#[derive(Default, Debug, PartialEq)]
struct DayStats {
    views: u64,
    downloads: u64,
    revenue: f64,
}

impl DayStats {
    /// Vues + téléchargements de la journée : c'est ce qui décide du classement.
    fn activity(&self) -> u64 {
        self.views + self.downloads
    }
}

/// Une ligne du classement.
struct ProjectLine {
    name: String,
    day: DayStats,
}

impl ModrinthStats {
    pub fn new(settings: Settings) -> ModrinthStats {
        ModrinthStats {
            client: reqwest::Client::new(),
            token: settings.token,
            top_projects: settings.top_projects,
        }
    }

    /// Construit le bilan de la veille (de minuit à minuit, heure de Paris).
    pub async fn yesterday_report(&self) -> anyhow::Result<String> {
        self.report_days_ago(1).await
    }

    /// Construit le bilan d'il y a `days_ago` jours : 1 = hier, 2 = avant-hier…
    pub async fn report_days_ago(&self, days_ago: u64) -> anyhow::Result<String> {
        let day = paris_today() - Days::new(days_ago);
        self.report_between(day, day).await
    }

    /// Construit le bilan cumulé des `days` derniers jours complets : 7 = d'il y a 7 jours à hier.
    pub async fn report_last_days(&self, days: u64) -> anyhow::Result<String> {
        let today = paris_today();
        self.report_between(today - Days::new(days), today - Days::new(1)).await
    }

    /// Construit le bilan du jour `first` au jour `last`, tous les deux compris.
    async fn report_between(&self, first: NaiveDate, last: NaiveDate) -> anyhow::Result<String> {
        let (start, end) = (paris_midnight(first), paris_midnight(last + Days::new(1)));

        // Sans le droit « Read payouts », Modrinth refuse toute la requête dès qu'on demande
        // les revenus : on réessaie alors sans eux, pour avoir au moins les vues et téléchargements.
        if let Some(response) = self.fetch(start, end, true).await? {
            return Ok(format_report(first, last, &summarize(response), true, self.top_projects));
        }
        log::warn!("Token Modrinth sans le droit « Read payouts » : bilan sans les revenus");
        match self.fetch(start, end, false).await? {
            Some(response) => Ok(format_report(first, last, &summarize(response), false, self.top_projects)),
            None => anyhow::bail!("Modrinth refuse le token : vérifie MODRINTH_TOKEN et son droit « Read analytics »"),
        }
    }

    /// Demande à Modrinth les vues et téléchargements (et les revenus si `with_revenue`)
    /// de chaque projet entre `start` et `end`. `None` si Modrinth refuse le token (401).
    async fn fetch(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        with_revenue: bool,
    ) -> anyhow::Result<Option<AnalyticsResponse>> {
        let by_project = serde_json::json!({ "bucket_by": ["project_id"] });
        let mut metrics = serde_json::json!({
            "project_views": by_project,
            "project_downloads": by_project,
        });
        if with_revenue {
            metrics["project_revenue"] = by_project;
        }
        let body = serde_json::json!({
            "time_range": {
                "start": start.to_rfc3339(),
                "end": end.to_rfc3339(),
                "resolution": { "slices": 1 }, // Toute la période d'un seul bloc.
            },
            "return_metrics": metrics,
        });

        let response = self
            .client
            .post("https://api.modrinth.com/v3/analytics")
            .header("User-Agent", "matheo-bot") // Modrinth demande un User-Agent qui identifie le programme.
            .header("Authorization", &self.token) // Modrinth attend le token seul, sans "Bearer".
            .json(&body)
            .send()
            .await?;

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(None);
        }
        if !status.is_success() {
            let detail = response.text().await.unwrap_or_default();
            anyhow::bail!("Modrinth a répondu {status} : {detail}");
        }
        Ok(Some(response.json().await?))
    }
}

/// La date d'aujourd'hui à Paris.
fn paris_today() -> NaiveDate {
    Utc::now().with_timezone(&Paris).date_naive()
}

/// Minuit (heure de Paris) au début de `day`, converti en UTC pour l'API.
fn paris_midnight(day: NaiveDate) -> DateTime<Utc> {
    let midnight = day.and_hms_opt(0, 0, 0).expect("minuit existe toujours");
    Paris
        .from_local_datetime(&midnight)
        .earliest()
        .expect("pas de changement d'heure à minuit en France")
        .with_timezone(&Utc)
}

/// Additionne les chiffres de chaque projet et les trie du plus actif au moins actif ce jour-là.
fn summarize(response: AnalyticsResponse) -> Vec<ProjectLine> {
    let mut days: HashMap<String, DayStats> = HashMap::new();
    for entry in response.metrics.into_iter().flatten() {
        let day = days.entry(entry.source_project).or_default();
        day.views += entry.views.unwrap_or(0);
        day.downloads += entry.downloads.unwrap_or(0);
        day.revenue += entry.revenue.map(|amount| amount.value()).unwrap_or(0.0);
    }

    let mut lines: Vec<ProjectLine> = days
        .into_iter()
        .map(|(id, day)| {
            let name = response.projects.get(&id).map(|p| p.name.clone()).unwrap_or(id);
            ProjectLine { name, day }
        })
        .collect();
    // Seule la journée compte, pas les totaux depuis la création du projet.
    lines.sort_by(|a, b| b.day.activity().cmp(&a.day.activity()).then(a.name.cmp(&b.name)));
    lines
}

/// Construit le texte envoyé sur Telegram, à partir de `messages.toml`.
/// Le bilan va du jour `first` au jour `last` (identiques pour une seule journée).
/// `with_revenue` vaut `false` si Modrinth a refusé les revenus. Seuls les `top` projets
/// les plus actifs sont détaillés ; ceux sans vue ni téléchargement n'y figurent pas.
fn format_report(first: NaiveDate, last: NaiveDate, lines: &[ProjectLine], with_revenue: bool, top: usize) -> String {
    let m = &*MESSAGES;
    let total = DayStats {
        views: lines.iter().map(|line| line.day.views).sum(),
        downloads: lines.iter().map(|line| line.day.downloads).sum(),
        revenue: lines.iter().map(|line| line.day.revenue).sum(),
    };

    let mut ranking = String::new();
    let active: Vec<&ProjectLine> = lines.iter().filter(|line| line.day.activity() > 0).take(top).collect();
    if !active.is_empty() {
        ranking.push_str(if first == last { &m.top_header } else { &m.top_header_period });
        for (rank, line) in active.into_iter().enumerate() {
            let revenue = if with_revenue {
                fill(&m.project_revenue, &[("revenue", &money(line.day.revenue))])
            } else {
                String::new()
            };
            ranking.push_str(&fill(
                &m.project,
                &[
                    ("rank", &(rank + 1)),
                    ("name", &line.name),
                    ("views", &thousands(line.day.views)),
                    ("downloads", &thousands(line.day.downloads)),
                    ("revenue", &revenue),
                ],
            ));
        }
    }

    let date = if first == last {
        format_date(first)
    } else {
        fill(&m.period, &[("start", &format_date(first)), ("end", &format_date(last))])
    };
    let revenue = if with_revenue { money(total.revenue) } else { m.revenue_unavailable.clone() };
    fill(
        &m.report,
        &[
            ("date", &date),
            ("views", &thousands(total.views)),
            ("downloads", &thousands(total.downloads)),
            ("revenue", &revenue),
            ("top", &ranking),
        ],
    )
}

/// 2026-12-08 -> "mardi 8 décembre" (noms et ordre définis dans `messages.toml`).
fn format_date(day: NaiveDate) -> String {
    fill(
        &MESSAGES.date,
        &[
            ("weekday", &MESSAGES.weekdays[day.weekday().num_days_from_monday() as usize]),
            ("day", &day.day()),
            ("month", &MESSAGES.months[day.month0() as usize]),
        ],
    )
}

/// 1234567 -> "1 234 567"
fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push_str(&MESSAGES.thousands_separator);
        }
        text.push(digit);
    }
    text
}

/// 1.5 -> "1,50 $"
fn money(amount: f64) -> String {
    // "+ 0.0" transforme -0.0 (la somme d'une liste vide en Rust) en 0.0, sinon on afficherait "-0,00 $".
    let amount = format!("{:.2}", amount + 0.0).replace('.', &MESSAGES.decimal_separator);
    fill(&MESSAGES.money, &[("amount", &amount)])
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    use super::*;

    /// Une réponse au format de `POST /v3/analytics`, avec deux projets.
    fn response() -> AnalyticsResponse {
        serde_json::from_value(serde_json::json!({
            "metrics": [[
                { "source_project": "AAA", "metric_kind": "views", "views": 1200 },
                { "source_project": "AAA", "metric_kind": "downloads", "downloads": 300 },
                { "source_project": "AAA", "metric_kind": "revenue", "revenue": "0.80" },
                { "source_project": "BBB", "metric_kind": "views", "views": 40 },
                { "source_project": "BBB", "metric_kind": "downloads", "downloads": 5 },
                { "source_project": "BBB", "metric_kind": "revenue", "revenue": 0.05 },
            ]],
            "projects": {
                "AAA": { "name": "Gros projet", "downloads": 50000, "slug": "gros" },
                "BBB": { "name": "Petit projet", "downloads": 800 },
            },
            "users": {},
            "project_events": [],
        }))
        .unwrap()
    }

    #[test]
    fn sums_metrics_per_project_most_active_first() {
        let lines = summarize(response());
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].name, "Gros projet");
        assert_eq!(lines[0].day, DayStats { views: 1200, downloads: 300, revenue: 0.80 });
        assert_eq!(lines[1].name, "Petit projet");
    }

    #[test]
    fn ranks_by_activity_of_the_day_only() {
        let response = serde_json::from_value(serde_json::json!({
            "metrics": [[
                { "source_project": "OLD", "views": 10, "downloads": 5 },
                { "source_project": "NEW", "views": 90, "downloads": 20 },
                { "source_project": "IDLE", "views": 0, "downloads": 0 },
            ]],
            // "downloads" ici = total depuis la création : il ne doit pas influencer le classement.
            "projects": {
                "OLD": { "name": "Ancien", "downloads": 50000 },
                "NEW": { "name": "Nouveau", "downloads": 110 },
                "IDLE": { "name": "Inactif", "downloads": 90000 },
            },
        }))
        .unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let text = format_report(day, day, &summarize(response), true, 3);
        assert!(position(&text, "Nouveau") < position(&text, "Ancien"));
        assert!(!text.contains("Inactif"), "pas de projet sans activité ce jour-là");
    }

    // Ces tests vérifient le contenu (chiffres, noms, ordre), pas la formulation :
    // on peut modifier messages.toml sans les casser.

    /// Position de `part` dans `text`, ou échec du test s'il n'y est pas.
    fn position(text: &str, part: &str) -> usize {
        text.find(part).unwrap_or_else(|| panic!("« {part} » absent de :\n{text}"))
    }

    #[test]
    fn formats_report() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let text = format_report(day, day, &summarize(response()), true, 3);
        position(&text, "mardi 8 décembre");
        // Totaux de la journée, tous projets confondus.
        position(&text, "1 240");
        position(&text, "305");
        position(&text, "0,85 $");
        // Le projet le plus actif d'abord, avec ses propres chiffres.
        let gros = position(&text, "Gros projet");
        let petit = position(&text, "Petit projet");
        assert!(gros < petit);
        position(&text, "1 200");
        position(&text, "0,80 $");
    }

    #[test]
    fn formats_report_over_several_days() {
        let first = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let last = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let text = format_report(first, last, &summarize(response()), true, 3);
        assert!(position(&text, "lundi 30 novembre") < position(&text, "dimanche 6 décembre"));
        position(&text, MESSAGES.top_header_period.trim());
        position(&text, "1 240");
    }

    #[test]
    fn empty_day() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let text = format_report(day, day, &[], true, 3);
        position(&text, "0,00 $");
        assert!(!text.contains(MESSAGES.top_header.trim()), "pas de classement sans projet");
    }

    #[test]
    fn report_without_revenue() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let text = format_report(day, day, &summarize(response()), false, 3);
        position(&text, &MESSAGES.revenue_unavailable);
        position(&text, "Gros projet");
        assert!(!text.contains("0,80"), "aucun montant quand les revenus sont indisponibles");
    }

    #[test]
    fn shows_only_the_top_projects() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let top_1 = format_report(day, day, &summarize(response()), true, 1);
        position(&top_1, "Gros projet");
        assert!(!top_1.contains("Petit projet"));
        // Les totaux comptent quand même tous les projets.
        position(&top_1, "1 240");

        let none = format_report(day, day, &summarize(response()), true, 0);
        assert!(!none.contains(MESSAGES.top_header.trim()));
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1 000");
        assert_eq!(thousands(1234567), "1 234 567");
        assert_eq!(money(12.346), "12,35 $");
    }

    #[test]
    fn day_boundaries_follow_paris_time() {
        // En hiver, Paris = UTC+1 : minuit à Paris = 23h UTC la veille.
        let winter = paris_midnight(NaiveDate::from_ymd_opt(2026, 12, 8).unwrap());
        assert_eq!(winter.to_rfc3339(), "2026-12-07T23:00:00+00:00");
        // En été, Paris = UTC+2.
        let summer = paris_midnight(NaiveDate::from_ymd_opt(2026, 7, 8).unwrap());
        assert_eq!(summer.to_rfc3339(), "2026-07-07T22:00:00+00:00");
    }
}
