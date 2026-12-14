//! Typed 17-view `Route` enum, smart landing route resolver, and browser-style route history.

use warmon_app::WikiSearchMode;
use warmon_domain::{AppConfig, InventorySource, LandingRoutePref};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum WorldTab {
    #[default]
    World,
    Arbis,
    Dailies,
    Baro,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum MarketTab {
    #[default]
    Browse,
    Sell,
    Buy,
    MyRivens,
    Alerts,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RunAnalysisTab {
    #[default]
    Arbitrations,
    ProfitTaker,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum StatsTab {
    #[default]
    Tracking,
    Personal,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SettingsCategory {
    #[default]
    General,
    Notifications,
    Inventory,
    Overlay,
    Appearance,
    About,
}

/// Complete typed route catalog across all 17 WarMon views (`06-app-shell-theming-and-i18n.md §1`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Route {
    Setup,
    Dashboard,
    Inventory,
    Foundry,
    Mastery,
    Relics,
    Rivens,
    Market {
        tab: MarketTab,
    },
    MarketAnalysis,
    World {
        tab: WorldTab,
    },
    Syndicates,
    Missions,
    RunAnalysis {
        tab: RunAnalysisTab,
        run_id: Option<String>,
        node_filter: Option<String>,
    },
    Stats {
        tab: StatsTab,
    },
    Wiki {
        mode: WikiSearchMode,
    },
    Settings {
        category: SettingsCategory,
    },
}

impl Route {
    /// Sidebar identifier matching `workspaces.toml` `sidebar_order`.
    pub fn sidebar_id(&self) -> Option<&'static str> {
        match self {
            Self::Setup => None,
            Self::Dashboard => Some("dashboard"),
            Self::Inventory => Some("inventory"),
            Self::Foundry => Some("foundry"),
            Self::Mastery => Some("mastery"),
            Self::Relics => Some("relics"),
            Self::Rivens => Some("rivens"),
            Self::Market { .. } => Some("market"),
            Self::MarketAnalysis => Some("market_analysis"),
            Self::World { .. } => Some("world"),
            Self::Syndicates => Some("syndicates"),
            Self::Missions => Some("missions"),
            Self::RunAnalysis { .. } => Some("run_analysis"),
            Self::Stats { .. } => Some("stats"),
            Self::Wiki { .. } => Some("wiki"),
            Self::Settings { .. } => Some("settings"),
        }
    }

    pub fn from_sidebar_id(id: &str) -> Option<Self> {
        match id {
            "dashboard" => Some(Self::Dashboard),
            "inventory" => Some(Self::Inventory),
            "foundry" => Some(Self::Foundry),
            "mastery" => Some(Self::Mastery),
            "relics" => Some(Self::Relics),
            "rivens" => Some(Self::Rivens),
            "market" => Some(Self::Market {
                tab: MarketTab::Browse,
            }),
            "market_analysis" => Some(Self::MarketAnalysis),
            "world" => Some(Self::World {
                tab: WorldTab::World,
            }),
            "syndicates" => Some(Self::Syndicates),
            "missions" => Some(Self::Missions),
            "run_analysis" => Some(Self::RunAnalysis {
                tab: RunAnalysisTab::Arbitrations,
                run_id: None,
                node_filter: None,
            }),
            "stats" => Some(Self::Stats {
                tab: StatsTab::Tracking,
            }),
            "wiki" => Some(Self::Wiki {
                mode: WikiSearchMode::Item,
            }),
            "settings" => Some(Self::Settings {
                category: SettingsCategory::General,
            }),
            _ => None,
        }
    }

    /// Parse a CLI `--route` spec such as `world:dailies`, `market:sell`, `settings:appearance`,
    /// or any top-level sidebar ID (`inventory`, `foundry`, `dashboard`, etc.).
    pub fn parse_cli_route(spec: &str) -> Option<Self> {
        let trimmed = spec.trim().to_ascii_lowercase();
        if let Some((base, sub)) = trimmed.split_once(':') {
            match base {
                "world" => {
                    let tab = match sub {
                        "world" => WorldTab::World,
                        "arbis" | "arbitrations" => WorldTab::Arbis,
                        "dailies" => WorldTab::Dailies,
                        "baro" => WorldTab::Baro,
                        _ => return None,
                    };
                    return Some(Self::World { tab });
                }
                "market" => {
                    let tab = match sub {
                        "browse" => MarketTab::Browse,
                        "sell" => MarketTab::Sell,
                        "buy" => MarketTab::Buy,
                        "rivens" | "my_rivens" => MarketTab::MyRivens,
                        "alerts" => MarketTab::Alerts,
                        _ => return None,
                    };
                    return Some(Self::Market { tab });
                }
                "run_analysis" | "runs" => {
                    let tab = match sub {
                        "arbis" | "arbitrations" => RunAnalysisTab::Arbitrations,
                        "pt" | "profit_taker" => RunAnalysisTab::ProfitTaker,
                        _ => return None,
                    };
                    return Some(Self::RunAnalysis {
                        tab,
                        run_id: None,
                        node_filter: None,
                    });
                }
                "stats" => {
                    let tab = match sub {
                        "tracking" => StatsTab::Tracking,
                        "personal" => StatsTab::Personal,
                        _ => return None,
                    };
                    return Some(Self::Stats { tab });
                }
                "settings" => {
                    let category = match sub {
                        "general" => SettingsCategory::General,
                        "notifications" => SettingsCategory::Notifications,
                        "inventory" => SettingsCategory::Inventory,
                        "overlay" => SettingsCategory::Overlay,
                        "appearance" => SettingsCategory::Appearance,
                        "about" => SettingsCategory::About,
                        _ => return None,
                    };
                    return Some(Self::Settings { category });
                }
                _ => return None,
            }
        }
        match trimmed.as_str() {
            "dailies" => Some(Self::World {
                tab: WorldTab::Dailies,
            }),
            "arbis" => Some(Self::World {
                tab: WorldTab::Arbis,
            }),
            "baro" => Some(Self::World {
                tab: WorldTab::Baro,
            }),
            "setup" => Some(Self::Setup),
            other => Self::from_sidebar_id(other),
        }
    }

    /// Resolve smart landing route per `06-app-shell-theming-and-i18n.md §1`.
    pub fn smart_landing(cfg: &AppConfig) -> Self {
        if !cfg.setup_completed {
            return Self::Setup;
        }
        match cfg.landing_route {
            LandingRoutePref::Dashboard => Self::Dashboard,
            LandingRoutePref::LastActive => cfg
                .last_active_route
                .as_deref()
                .and_then(Self::from_sidebar_id)
                .unwrap_or(Self::World {
                    tab: WorldTab::World,
                }),
            LandingRoutePref::Smart => {
                if cfg.inventory_source == InventorySource::None {
                    Self::World {
                        tab: WorldTab::World,
                    }
                } else {
                    Self::Inventory
                }
            }
        }
    }
}

/// Browser-style `Alt+Left` / `Alt+Right` route navigation history.
#[derive(Debug, Clone)]
pub struct RouteHistory {
    entries: Vec<Route>,
    cursor: usize,
}

impl RouteHistory {
    pub fn new(initial: Route) -> Self {
        Self {
            entries: vec![initial],
            cursor: 0,
        }
    }

    pub fn current(&self) -> &Route {
        &self.entries[self.cursor]
    }

    pub fn push(&mut self, route: Route) {
        if self.current() == &route {
            return;
        }
        self.entries.truncate(self.cursor + 1);
        self.entries.push(route);
        self.cursor = self.entries.len() - 1;
    }

    pub fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    pub fn back(&mut self) -> Option<&Route> {
        if self.can_go_back() {
            self.cursor -= 1;
            Some(self.current())
        } else {
            None
        }
    }

    pub fn forward(&mut self) -> Option<&Route> {
        if self.can_go_forward() {
            self.cursor += 1;
            Some(self.current())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_landing_and_route_history_work() {
        let mut cfg = AppConfig::default();
        assert_eq!(Route::smart_landing(&cfg), Route::Setup);

        cfg.setup_completed = true;
        assert_eq!(
            Route::smart_landing(&cfg),
            Route::World {
                tab: WorldTab::World
            }
        );

        cfg.inventory_source = InventorySource::LiveMemory;
        assert_eq!(Route::smart_landing(&cfg), Route::Inventory);

        let mut hist = RouteHistory::new(Route::Inventory);
        hist.push(Route::Wiki {
            mode: WikiSearchMode::Item,
        });
        hist.push(Route::Settings {
            category: SettingsCategory::About,
        });
        assert!(hist.can_go_back());
        assert_eq!(
            hist.back(),
            Some(&Route::Wiki {
                mode: WikiSearchMode::Item
            })
        );
        assert!(hist.can_go_forward());
        assert_eq!(
            hist.forward(),
            Some(&Route::Settings {
                category: SettingsCategory::About
            })
        );
        assert_eq!(
            Route::parse_cli_route("world:dailies"),
            Some(Route::World {
                tab: WorldTab::Dailies
            })
        );
        assert_eq!(
            Route::parse_cli_route("dailies"),
            Some(Route::World {
                tab: WorldTab::Dailies
            })
        );
    }
}
