use chrono::Local;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
            ",
        )
        .map_err(|e| format!("Schema error: {}", e))?;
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
