#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HockeyEvent {
    GoalHome,
    GoalAway,
    PeriodChange,
}

#[derive(Debug, Clone)]
pub struct HockeyLogic {
    prev_home: u32,
    prev_away: u32,
    prev_period: String,
}

impl Default for HockeyLogic {
    fn default() -> Self {
        Self::new()
    }
}

impl HockeyLogic {
    pub fn new() -> Self {
        Self {
            prev_home: 0,
            prev_away: 0,
            prev_period: "1".to_string(),
        }
    }

    pub fn process_update(&mut self, home: u32, away: u32, period: &str) -> Option<HockeyEvent> {
        let mut evt = None;
        if home > self.prev_home {
            evt = Some(HockeyEvent::GoalHome);
        } else if away > self.prev_away {
            evt = Some(HockeyEvent::GoalAway);
        } else if period != self.prev_period {
            evt = Some(HockeyEvent::PeriodChange);
        }
        self.prev_home = home;
        self.prev_away = away;
        self.prev_period = period.to_string();
        evt
    }

    pub fn sync(&mut self, home: u32, away: u32, period: &str) {
        self.prev_home = home;
        self.prev_away = away;
        self.prev_period = period.to_string();
    }

    pub fn reset(&mut self) {
        self.prev_home = 0;
        self.prev_away = 0;
        self.prev_period = "1".to_string();
    }
}
