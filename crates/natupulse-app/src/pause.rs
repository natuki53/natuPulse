//! 手動停止を保持したまま、同時に成立する自動停止の理由を切り替える。

use crate::games::Clients;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pause {
    #[default]
    Running,
    Manual,
    Vrchat,
    Game,
}

impl Pause {
    pub fn active(self) -> bool {
        self != Self::Running
    }

    pub fn automatic(self) -> bool {
        matches!(self, Self::Vrchat | Self::Game)
    }

    pub fn action_key(self) -> &'static str {
        match self {
            Self::Running => "menu.pause",
            Self::Manual => "menu.resume",
            Self::Vrchat => "menu.vrchat_paused",
            Self::Game => "menu.game_paused",
        }
    }

    pub fn title_key(self) -> &'static str {
        match self {
            Self::Running => "app.name",
            Self::Manual => "tray.paused",
            Self::Vrchat => "tray.vrchat_paused",
            Self::Game => "tray.game_paused",
        }
    }
}

#[derive(Default)]
pub struct PauseState {
    manual: bool,
    detected: Clients,
}

impl PauseState {
    pub fn reason(&self) -> Pause {
        if self.detected.vrchat {
            Pause::Vrchat
        } else if self.detected.game {
            Pause::Game
        } else if self.manual {
            Pause::Manual
        } else {
            Pause::Running
        }
    }

    pub fn toggle_manual(&mut self) -> bool {
        if self.reason().automatic() {
            return false;
        }
        self.manual = !self.manual;
        true
    }

    pub fn detect(
        &mut self,
        vrchat: bool,
        game: bool,
        probe: impl FnOnce() -> Option<Clients>,
    ) -> bool {
        let before = self.reason();
        // 一時的な列挙失敗で再開しない。設定をオフにした理由だけはすぐに解除する。
        if vrchat || game {
            if let Some(current) = probe() {
                self.detected = current;
            }
        }
        self.detected.vrchat &= vrchat;
        self.detected.game &= game;
        self.reason() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_and_failed_probes_preserve_manual_pause() {
        let mut state = PauseState::default();
        assert!(!state.detect(false, false, || unreachable!()));
        assert_eq!(state.reason(), Pause::Running);
        assert!(state.toggle_manual());
        for vrchat in [false, true] {
            assert!(state.detect(vrchat, !vrchat, || Some(Clients {
                vrchat,
                game: !vrchat
            })));
            assert!(!state.toggle_manual());
            assert!(!state.detect(vrchat, !vrchat, || None));
            assert!(state.reason().automatic());
            assert!(state.detect(false, false, || unreachable!()));
            assert_eq!(state.reason(), Pause::Manual);
        }
        assert!(state.toggle_manual());
        assert_eq!(state.reason(), Pause::Running);
    }

    #[test]
    fn resume_only_after_the_last_game_or_enabled_reason_ends() {
        let mut state = PauseState::default();
        let both = || {
            Some(Clients {
                vrchat: true,
                game: true,
            })
        };
        let game = || {
            Some(Clients {
                vrchat: false,
                game: true,
            })
        };
        assert!(state.detect(false, true, game));
        assert_eq!(state.reason(), Pause::Game);
        assert!(state.detect(true, true, both));
        assert_eq!(state.reason(), Pause::Vrchat);
        assert!(state.detect(false, true, || None));
        assert_eq!(state.reason(), Pause::Game);
        assert!(!state.detect(true, true, game));
        assert!(state.detect(true, true, || Some(Clients::default())));
        assert_eq!(state.reason(), Pause::Running);
        assert!(!state.detect(true, false, game));
        assert!(state.detect(true, true, both));
        assert!(!state.detect(true, false, both));
        assert_eq!(state.reason(), Pause::Vrchat);
        assert!(state.detect(false, false, || unreachable!()));
    }
}
