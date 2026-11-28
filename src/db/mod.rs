use chrono::Local;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::core::state::RosterPlayer;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameRecord {
    pub id: i64,
    pub home_team: String,
    pub away_team: String,
    pub home_score: i64,
    pub away_score: i64,
    pub home_shots: i64,
    pub away_shots: i64,
    pub periods_played: i64,
    pub status: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub venue: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameEventRecord {
    pub id: i64,
    pub game_id: i64,
    pub event_type: String,
    pub team: String,
    pub period: i64,
    pub game_time: String,
    pub player_number: String,
    pub player_name: String,
    pub assist1_number: String,
    pub assist1_name: String,
    pub assist2_number: String,
    pub assist2_name: String,
    pub penalty_minutes: i64,
    pub penalty_type: String,
    pub details: String,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerStatRecord {
    pub player_number: String,
    pub player_name: String,
    pub team: String,
    pub games_played: i64,
    pub goals: i64,
    pub assists: i64,
    pub points: i64,
    pub penalty_minutes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedTeam {
    pub id: i64,
    pub name: String,
    pub short_name: String,
    pub logo: String,
    pub primary_color: String,
    pub secondary_color: String,
    pub accent_color: String,
    pub updated_at: Option<String>,
    pub players: Vec<RosterPlayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthorizedDevice {
    pub id: i64,
    pub device_name: String,
    pub status: String,
    pub ip_address: String,
    pub user_agent: String,
    pub created_at: Option<String>,
    pub last_seen: Option<String>,
}

pub fn default_db_path() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("slap").join("slap.db")
}

pub struct Database {
    pub db_path: PathBuf,
}

impl Database {
    pub fn open(path: Option<&Path>) -> Result<Self, String> {
        let db_path = path.map(PathBuf::from).unwrap_or_else(default_db_path);
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("DB dir error: {}", e))?;
        }
        let db = Self { db_path };
        db.init_with_recovery()?;
        Ok(db)
    }

    fn connect(&self) -> Result<Connection, String> {
        let conn = Connection::open(&self.db_path).map_err(|e| format!("DB open error: {}", e))?;
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
        Ok(conn)
    }

    fn init_with_recovery(&self) -> Result<(), String> {
        if self.db_path.exists() {
            let healthy = self
                .connect()
                .and_then(|c| {
                    c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                        .map_err(|e| e.to_string())
                })
                .map(|res| res == "ok")
                .unwrap_or(false);
            if !healthy {
                let bak = self.db_path.with_extension(format!(
                    "corrupted.{}.db",
                    Local::now().format("%Y%m%d_%H%M%S")
                ));
                let _ = std::fs::rename(&self.db_path, bak);
            }
        }
        self.create_schema()
    }

    fn create_schema(&self) -> Result<(), String> {
        let conn = self.connect()?;
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS games (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                home_team TEXT NOT NULL DEFAULT 'HOME',
                away_team TEXT NOT NULL DEFAULT 'AWAY',
                home_score INTEGER DEFAULT 0,
                away_score INTEGER DEFAULT 0,
                home_shots INTEGER DEFAULT 0,
                away_shots INTEGER DEFAULT 0,
                periods_played INTEGER DEFAULT 0,
                status TEXT DEFAULT 'in_progress',
                started_at TEXT,
                ended_at TEXT,
                venue TEXT DEFAULT '',
                notes TEXT DEFAULT '',
                created_at TEXT DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS game_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                game_id INTEGER NOT NULL,
                event_type TEXT NOT NULL,
                team TEXT DEFAULT '',
                period INTEGER DEFAULT 0,
                game_time TEXT DEFAULT '',
                player_number TEXT DEFAULT '',
                player_name TEXT DEFAULT '',
                assist1_number TEXT DEFAULT '',
                assist1_name TEXT DEFAULT '',
                assist2_number TEXT DEFAULT '',
                assist2_name TEXT DEFAULT '',
                penalty_minutes INTEGER DEFAULT 0,
                penalty_type TEXT DEFAULT '',
                details TEXT DEFAULT '',
                created_at TEXT DEFAULT CURRENT_TIMESTAMP,
                FOREIGN KEY (game_id) REFERENCES games(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS player_stats (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                player_number TEXT NOT NULL,
                player_name TEXT NOT NULL,
                team TEXT NOT NULL,
                season TEXT DEFAULT '2026',
                games_played INTEGER DEFAULT 0,
                goals INTEGER DEFAULT 0,
                assists INTEGER DEFAULT 0,
                penalty_minutes INTEGER DEFAULT 0,
                UNIQUE(player_number, team, season)
            );
            CREATE TABLE IF NOT EXISTS saved_teams (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                short_name TEXT NOT NULL DEFAULT 'TM',
                logo TEXT NOT NULL DEFAULT '/logos/home.svg',
                primary_color TEXT NOT NULL DEFAULT '#1d6ce0',
                secondary_color TEXT NOT NULL DEFAULT '#0f3f8f',
                accent_color TEXT NOT NULL DEFAULT '#38bdf8',
                updated_at TEXT DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS saved_players (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                team_id INTEGER NOT NULL,
                number TEXT NOT NULL,
                name TEXT NOT NULL,
                position TEXT NOT NULL DEFAULT 'F',
                goals INTEGER NOT NULL DEFAULT 0,
                assists INTEGER NOT NULL DEFAULT 0,
                UNIQUE(team_id, number),
                FOREIGN KEY (team_id) REFERENCES saved_teams(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS authorized_devices (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                device_name TEXT NOT NULL,
                token_hash TEXT NOT NULL UNIQUE,
                status TEXT NOT NULL DEFAULT 'pending',
                ip_address TEXT NOT NULL DEFAULT '',
                user_agent TEXT NOT NULL DEFAULT '',
                created_at TEXT DEFAULT CURRENT_TIMESTAMP,
                last_seen TEXT DEFAULT CURRENT_TIMESTAMP
            );
            ",
        )
        .map_err(|e| format!("Schema error: {}", e))?;
        self.seed_default_teams_if_empty()?;
        Ok(())
    }

    pub fn create_game(&self, home_team: &str, away_team: &str, venue: &str) -> Result<i64, String> {
        let conn = self.connect()?;
        let now = Local::now().to_rfc3339();
        conn.execute(
            "INSERT INTO games (home_team, away_team, status, started_at, venue) VALUES (?1, ?2, 'in_progress', ?3, ?4)",
            params![home_team, away_team, now, venue],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub fn get_current_game(&self) -> Result<Option<GameRecord>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, home_team, away_team, home_score, away_score, home_shots, away_shots,
                        periods_played, status, started_at, ended_at, venue, notes
                 FROM games WHERE status = 'in_progress' ORDER BY id DESC LIMIT 1",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query_map([], map_game_row).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next() {
            Ok(Some(row.map_err(|e| e.to_string())?))
        } else {
            Ok(None)
        }
    }

    pub fn get_game(&self, game_id: i64) -> Result<Option<GameRecord>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, home_team, away_team, home_score, away_score, home_shots, away_shots,
                        periods_played, status, started_at, ended_at, venue, notes
                 FROM games WHERE id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query_map([game_id], map_game_row).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next() {
            Ok(Some(row.map_err(|e| e.to_string())?))
        } else {
            Ok(None)
        }
    }

    pub fn get_recent_games(&self, limit: i64) -> Result<Vec<GameRecord>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, home_team, away_team, home_score, away_score, home_shots, away_shots,
                        periods_played, status, started_at, ended_at, venue, notes
                 FROM games ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit], map_game_row)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn end_game(&self, game_id: i64, status: &str, home_score: i64, away_score: i64, home_shots: i64, away_shots: i64) -> Result<bool, String> {
        let conn = self.connect()?;
        let now = Local::now().to_rfc3339();
        let n = conn
            .execute(
                "UPDATE games SET status = ?1, ended_at = ?2, home_score = ?3, away_score = ?4, home_shots = ?5, away_shots = ?6, updated_at = ?2 WHERE id = ?7",
                params![status, now, home_score, away_score, home_shots, away_shots, game_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn delete_game(&self, game_id: i64) -> Result<bool, String> {
        let conn = self.connect()?;
        let n = conn
            .execute("DELETE FROM games WHERE id = ?1", [game_id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn log_goal(
        &self,
        game_id: i64,
        team: &str,
        period: i64,
        game_time: &str,
        player_number: &str,
        player_name: &str,
        assist1_number: &str,
        assist1_name: &str,
        assist2_number: &str,
        assist2_name: &str,
    ) -> Result<i64, String> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO game_events (game_id, event_type, team, period, game_time, player_number, player_name, assist1_number, assist1_name, assist2_number, assist2_name)
             VALUES (?1, 'goal', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![game_id, team, period, game_time, player_number, player_name, assist1_number, assist1_name, assist2_number, assist2_name],
        )
        .map_err(|e| e.to_string())?;
        let eid = conn.last_insert_rowid();

        if !player_number.is_empty() {
            upsert_stat(&conn, player_number, player_name, team, 1, 0, 0)?;
        }
        if !assist1_number.is_empty() {
            upsert_stat(&conn, assist1_number, assist1_name, team, 0, 1, 0)?;
        }
        if !assist2_number.is_empty() {
            upsert_stat(&conn, assist2_number, assist2_name, team, 0, 1, 0)?;
        }
        Ok(eid)
    }

    pub fn log_penalty(
        &self,
        game_id: i64,
        team: &str,
        period: i64,
        game_time: &str,
        player_number: &str,
        player_name: &str,
        penalty_minutes: i64,
        penalty_type: &str,
    ) -> Result<i64, String> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO game_events (game_id, event_type, team, period, game_time, player_number, player_name, penalty_minutes, penalty_type)
             VALUES (?1, 'penalty', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![game_id, team, period, game_time, player_number, player_name, penalty_minutes, penalty_type],
        )
        .map_err(|e| e.to_string())?;
        let eid = conn.last_insert_rowid();
        if !player_number.is_empty() {
            upsert_stat(&conn, player_number, player_name, team, 0, 0, penalty_minutes)?;
        }
        Ok(eid)
    }

    pub fn get_game_events(&self, game_id: i64) -> Result<Vec<GameEventRecord>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, game_id, event_type, team, period, game_time, player_number, player_name,
                        assist1_number, assist1_name, assist2_number, assist2_name,
                        penalty_minutes, penalty_type, details, created_at
                 FROM game_events WHERE game_id = ?1 ORDER BY id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([game_id], |r| {
                Ok(GameEventRecord {
                    id: r.get(0)?,
                    game_id: r.get(1)?,
                    event_type: r.get(2)?,
                    team: r.get(3)?,
                    period: r.get(4)?,
                    game_time: r.get(5)?,
                    player_number: r.get(6)?,
                    player_name: r.get(7)?,
                    assist1_number: r.get(8)?,
                    assist1_name: r.get(9)?,
                    assist2_number: r.get(10)?,
                    assist2_name: r.get(11)?,
                    penalty_minutes: r.get(12)?,
                    penalty_type: r.get(13)?,
                    details: r.get(14)?,
                    created_at: r.get(15)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_season_leaders(&self, stat: &str, limit: i64) -> Result<Vec<PlayerStatRecord>, String> {
        let order_col = match stat {
            "goals" => "goals DESC, (goals + assists) DESC",
            "assists" => "assists DESC, (goals + assists) DESC",
            "pim" | "penalty_minutes" => "penalty_minutes DESC",
            _ => "(goals + assists) DESC, goals DESC",
        };
        let sql = format!(
            "SELECT player_number, player_name, team, games_played, goals, assists,
                    (goals + assists) AS points, penalty_minutes
             FROM player_stats ORDER BY {} LIMIT ?1",
            order_col
        );
        let conn = self.connect()?;
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([limit], |r| {
                Ok(PlayerStatRecord {
                    player_number: r.get(0)?,
                    player_name: r.get(1)?,
                    team: r.get(2)?,
                    games_played: r.get(3)?,
                    goals: r.get(4)?,
                    assists: r.get(5)?,
                    points: r.get(6)?,
                    penalty_minutes: r.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn seed_default_teams_if_empty(&self) -> Result<(), String> {
        let conn = self.connect()?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM saved_teams", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if count > 0 {
            return Ok(());
        }
        drop(conn);

        let p = |num: &str, name: &str, pos: &str, g: u32, a: u32| RosterPlayer {
            number: num.to_string(),
            name: name.to_string(),
            position: pos.to_string(),
            goals: g,
            assists: a,
        };

        let presets = vec![
            ("FALCONS", "FAL", "/logos/home.svg", "#1d6ce0", "#0f3f8f", "#38bdf8", vec![
                p("19", "J. TORRES", "C", 14, 18),
                p("24", "M. CHEN", "RW", 11, 15),
                p("79", "C. KOWALSKI", "D", 4, 16),
                p("93", "D. PATEL", "LW", 9, 12),
                p("31", "S. MILLER", "G", 0, 1),
            ]),
            ("WOLVES", "WOL", "/logos/away.svg", "#dc2626", "#8b1414", "#fb923c", vec![
                p("14", "A. NOVAK", "C", 12, 11),
                p("54", "R. BROOKS", "D", 3, 14),
                p("91", "T. SATO", "RW", 15, 9),
                p("33", "L. BENNETT", "G", 0, 0),
            ]),
            ("DETROIT RED WINGS (1988)", "DET", "/logos/home.svg", "#ce1126", "#7f0a17", "#fda4af", vec![
                p("2", "RICK ZOMBO", "D", 0, 1),
                p("9", "JOHN CHABOT", "F", 1, 0),
                p("10", "GERARD GALLANT", "F", 0, 0),
                p("19", "STEVE YZERMAN", "F", 0, 0),
                p("20", "TIM HIGGINS", "F", 1, 0),
                p("24", "BOB PROBERT", "F", 1, 1),
                p("31", "GREG STEFAN", "G", 0, 0),
            ]),
            ("ST. LOUIS BLUES (1988)", "STL", "/logos/away.svg", "#002f87", "#001b52", "#fbbf24", vec![
                p("9", "DOUG GILMOUR", "F", 0, 1),
                p("15", "STEVE BOZEK", "F", 1, 0),
                p("16", "BRETT HULL", "F", 0, 0),
                p("22", "RICK MEAGHER", "F", 0, 1),
                p("24", "BERNIE FEDERKO", "F", 0, 0),
                p("31", "GREG MILLEN", "G", 0, 0),
            ]),
            ("UNITED STATES (1980)", "USA", "/logos/home.svg", "#1d4ed8", "#0f2d7a", "#ef4444", vec![
                p("3", "KEN MORROW", "D", 0, 0),
                p("10", "MARK JOHNSON", "F", 2, 0),
                p("16", "MARK PAVELICH", "F", 0, 2),
                p("21", "MIKE ERUZIONE", "F", 1, 0),
                p("25", "BUZZ SCHNEIDER", "F", 1, 0),
                p("30", "JIM CRAIG", "G", 0, 0),
            ]),
            ("SOVIET UNION (1980)", "URS", "/logos/away.svg", "#dc2626", "#7f1d1d", "#fbbf24", vec![
                p("10", "ALEKSANDR MALTSEV", "F", 1, 0),
                p("13", "BORIS MIKHAILOV", "F", 0, 0),
                p("17", "VLADIMIR KRUTOV", "F", 1, 1),
                p("24", "SERGEI MAKAROV", "F", 1, 0),
                p("20", "VLADISLAV TRETIAK", "G", 0, 0),
            ]),
        ];

        for (name, short_name, logo, prim, sec, acc, players) in presets {
            let _ = self.upsert_saved_team(None, name, short_name, logo, prim, sec, acc, &players)?;
        }
        Ok(())
    }

    pub fn list_saved_teams(&self) -> Result<Vec<SavedTeam>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, short_name, logo, primary_color, secondary_color, accent_color, updated_at
                 FROM saved_teams ORDER BY name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SavedTeam {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    short_name: r.get(2)?,
                    logo: r.get(3)?,
                    primary_color: r.get(4)?,
                    secondary_color: r.get(5)?,
                    accent_color: r.get(6)?,
                    updated_at: r.get(7)?,
                    players: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        let mut teams = Vec::new();
        for r in rows {
            teams.push(r.map_err(|e| e.to_string())?);
        }
        for t in &mut teams {
            t.players = self.load_saved_players(&conn, t.id)?;
        }
        Ok(teams)
    }

    pub fn get_saved_team(&self, id: i64) -> Result<Option<SavedTeam>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, short_name, logo, primary_color, secondary_color, accent_color, updated_at
                 FROM saved_teams WHERE id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query_map([id], |r| {
                Ok(SavedTeam {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    short_name: r.get(2)?,
                    logo: r.get(3)?,
                    primary_color: r.get(4)?,
                    secondary_color: r.get(5)?,
                    accent_color: r.get(6)?,
                    updated_at: r.get(7)?,
                    players: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        if let Some(row) = rows.next() {
            let mut team = row.map_err(|e| e.to_string())?;
            team.players = self.load_saved_players(&conn, team.id)?;
            Ok(Some(team))
        } else {
            Ok(None)
        }
    }

    fn load_saved_players(&self, conn: &Connection, team_id: i64) -> Result<Vec<RosterPlayer>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT number, name, position, goals, assists
                 FROM saved_players WHERE team_id = ?1
                 ORDER BY CAST(number AS INTEGER), number ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([team_id], |r| {
                Ok(RosterPlayer {
                    number: r.get(0)?,
                    name: r.get(1)?,
                    position: r.get(2)?,
                    goals: r.get::<_, i64>(3)? as u32,
                    assists: r.get::<_, i64>(4)? as u32,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_saved_team(
        &self,
        id: Option<i64>,
        name: &str,
        short_name: &str,
        logo: &str,
        primary_color: &str,
        secondary_color: &str,
        accent_color: &str,
        players: &[RosterPlayer],
    ) -> Result<SavedTeam, String> {
        let conn = self.connect()?;
        let now = Local::now().to_rfc3339();
        let clean_name = name.trim().to_uppercase();
        let clean_short = short_name.trim().to_uppercase();
        if clean_name.is_empty() {
            return Err("Team name required".to_string());
        }

        let team_id = if let Some(tid) = id {
            conn.execute(
                "UPDATE saved_teams
                 SET name = ?1, short_name = ?2, logo = ?3, primary_color = ?4, secondary_color = ?5, accent_color = ?6, updated_at = ?7
                 WHERE id = ?8",
                params![clean_name, clean_short, logo, primary_color, secondary_color, accent_color, now, tid],
            )
            .map_err(|e| e.to_string())?;
            tid
        } else {
            conn.execute(
                "INSERT INTO saved_teams (name, short_name, logo, primary_color, secondary_color, accent_color, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(name) DO UPDATE SET
                   short_name = excluded.short_name,
                   logo = excluded.logo,
                   primary_color = excluded.primary_color,
                   secondary_color = excluded.secondary_color,
                   accent_color = excluded.accent_color,
                   updated_at = excluded.updated_at",
                params![clean_name, clean_short, logo, primary_color, secondary_color, accent_color, now],
            )
            .map_err(|e| e.to_string())?;
            conn.query_row("SELECT id FROM saved_teams WHERE name = ?1", [&clean_name], |r| r.get::<_, i64>(0))
                .map_err(|e| e.to_string())?
        };

        conn.execute("DELETE FROM saved_players WHERE team_id = ?1", [team_id])
            .map_err(|e| e.to_string())?;
        for pl in players {
            let num = pl.number.trim();
            if num.is_empty() {
                continue;
            }
            conn.execute(
                "INSERT INTO saved_players (team_id, number, name, position, goals, assists)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(team_id, number) DO UPDATE SET
                   name = excluded.name,
                   position = excluded.position,
                   goals = excluded.goals,
                   assists = excluded.assists",
                params![
                    team_id,
                    num,
                    pl.name.trim().to_uppercase(),
                    pl.position.trim().to_uppercase(),
                    pl.goals as i64,
                    pl.assists as i64
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        drop(conn);
        self.get_saved_team(team_id)?
            .ok_or_else(|| "Failed to read back saved team".to_string())
    }

    pub fn delete_saved_team(&self, id: i64) -> Result<bool, String> {
        let conn = self.connect()?;
        let n = conn
            .execute("DELETE FROM saved_teams WHERE id = ?1", [id])
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn list_devices(&self) -> Result<Vec<AuthorizedDevice>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, device_name, status, ip_address, user_agent, created_at, last_seen
                 FROM authorized_devices ORDER BY CASE status WHEN 'pending' THEN 0 WHEN 'approved' THEN 1 ELSE 2 END, id DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AuthorizedDevice {
                    id: r.get(0)?,
                    device_name: r.get(1)?,
                    status: r.get(2)?,
                    ip_address: r.get(3)?,
                    user_agent: r.get(4)?,
                    created_at: r.get(5)?,
                    last_seen: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn find_device_by_token_hash(&self, token_hash: &str) -> Result<Option<AuthorizedDevice>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, device_name, status, ip_address, user_agent, created_at, last_seen
                 FROM authorized_devices WHERE token_hash = ?1",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query_map([token_hash], |r| {
                Ok(AuthorizedDevice {
                    id: r.get(0)?,
                    device_name: r.get(1)?,
                    status: r.get(2)?,
                    ip_address: r.get(3)?,
                    user_agent: r.get(4)?,
                    created_at: r.get(5)?,
                    last_seen: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        if let Some(r) = rows.next() {
            Ok(Some(r.map_err(|e| e.to_string())?))
        } else {
            Ok(None)
        }
    }

    pub fn insert_device(
        &self,
        device_name: &str,
        token_hash: &str,
        status: &str,
        ip_address: &str,
        user_agent: &str,
    ) -> Result<i64, String> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO authorized_devices (device_name, token_hash, status, ip_address, user_agent)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![device_name, token_hash, status, ip_address, user_agent],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub fn set_device_status(&self, id: i64, status: &str) -> Result<bool, String> {
        let conn = self.connect()?;
        let n = conn
            .execute(
                "UPDATE authorized_devices SET status = ?1, last_seen = CURRENT_TIMESTAMP WHERE id = ?2",
                params![status, id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn revoke_all_devices(&self) -> Result<usize, String> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE authorized_devices SET status = 'revoked' WHERE status != 'revoked'",
            [],
        )
        .map_err(|e| e.to_string())
    }

    pub fn touch_device_seen(&self, id: i64, ip_address: &str) -> Result<(), String> {
        let conn = self.connect()?;
        let _ = conn.execute(
            "UPDATE authorized_devices SET last_seen = CURRENT_TIMESTAMP, ip_address = CASE WHEN ?1 != '' THEN ?1 ELSE ip_address END WHERE id = ?2",
            params![ip_address, id],
        );
        Ok(())
    }
}

fn upsert_stat(
    conn: &Connection,
    player_number: &str,
    player_name: &str,
    team: &str,
    goals: i64,
    assists: i64,
    pim: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO player_stats (player_number, player_name, team, season, goals, assists, penalty_minutes)
         VALUES (?1, ?2, ?3, '2026', ?4, ?5, ?6)
         ON CONFLICT(player_number, team, season) DO UPDATE SET
           player_name = CASE WHEN excluded.player_name != '' THEN excluded.player_name ELSE player_name END,
           goals = goals + excluded.goals,
           assists = assists + excluded.assists,
           penalty_minutes = penalty_minutes + excluded.penalty_minutes",
        params![player_number, player_name, team, goals, assists, pim],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn map_game_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<GameRecord> {
    Ok(GameRecord {
        id: r.get(0)?,
        home_team: r.get(1)?,
        away_team: r.get(2)?,
        home_score: r.get(3)?,
        away_score: r.get(4)?,
        home_shots: r.get(5)?,
        away_shots: r.get(6)?,
        periods_played: r.get(7)?,
        status: r.get(8)?,
        started_at: r.get(9)?,
        ended_at: r.get(10)?,
        venue: r.get(11)?,
        notes: r.get(12)?,
    })
}
