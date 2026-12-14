//! Typed 17-view `Route` enum, smart landing route resolver, and browser-style route history.

use warmon_app::WikiSearchMode;
use warmon_domain::{AppConfig, InventorySource, LandingRoutePref, NavEntry};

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
    /// The **Nav Entry** this route highlights in the **Sidebar**.
    pub fn nav_entry(&self) -> Option<NavEntry> {
        Some(match self {
            Self::Setup => return None,
            Self::Dashboard => NavEntry::Dashboard,
            Self::Inventory => NavEntry::Inventory,
            Self::Foundry => NavEntry::Foundry,
            Self::Mastery => NavEntry::Mastery,
            Self::Relics => NavEntry::Relics,
            Self::Rivens => NavEntry::Rivens,
            Self::Market { .. } => NavEntry::Market,
            Self::MarketAnalysis => NavEntry::MarketAnalysis,
            Self::World { .. } => NavEntry::World,
            Self::Syndicates => NavEntry::Syndicates,
            Self::Missions => NavEntry::Missions,
            Self::RunAnalysis { .. } => NavEntry::RunAnalysis,
            Self::Stats { .. } => NavEntry::Stats,
            Self::Wiki { .. } => NavEntry::Wiki,
            Self::Settings { .. } => NavEntry::Settings,
        })
    }

    /// The route a **Nav Entry** opens.
    pub fn from_nav_entry(entry: NavEntry) -> Self {
        match entry {
            NavEntry::Dashboard => Self::Dashboard,
            NavEntry::Inventory => Self::Inventory,
            NavEntry::Foundry => Self::Foundry,
            NavEntry::Mastery => Self::Mastery,
            NavEntry::Relics => Self::Relics,
            NavEntry::Rivens => Self::Rivens,
            NavEntry::Market => Self::Market {
                tab: MarketTab::Browse,
            },
            NavEntry::MarketAnalysis => Self::MarketAnalysis,
            NavEntry::World => Self::World {
                tab: WorldTab::World,
            },
            NavEntry::Syndicates => Self::Syndicates,
            NavEntry::Missions => Self::Missions,
            NavEntry::RunAnalysis => Self::RunAnalysis {
                tab: RunAnalysisTab::Arbitrations,
                run_id: None,
                node_filter: None,
            },
            NavEntry::Stats => Self::Stats {
                tab: StatsTab::Tracking,
            },
            NavEntry::Wiki => Self::Wiki {
                mode: WikiSearchMode::Item,
            },
            NavEntry::Settings => Self::Settings {
                category: SettingsCategory::General,
            },
        }
    }

    /// Parse a CLI `--route` spec such as `world:dailies`, `market:sell`, `settings:appearance`,
    /// or any Nav Entry ID (`inventory`, `foundry`, `dashboard`, etc.).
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
            other => NavEntry::from_id(other).map(Self::from_nav_entry),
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
                .and_then(NavEntry::from_id)
                .map_or(
                    Self::World {
                        tab: WorldTab::World,
                    },
                    Self::from_nav_entry,
                ),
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
    fn every_nav_entry_opens_a_route_that_highlights_it() {
        for entry in warmon_domain::NavEntry::ALL {
            assert_eq!(Route::from_nav_entry(entry).nav_entry(), Some(entry));
        }
        assert_eq!(Route::Setup.nav_entry(), None);
    }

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

    #[test]
    fn every_nav_entry_id_works_as_a_cli_route() {
        for entry in NavEntry::ALL {
            assert_eq!(
                Route::parse_cli_route(entry.id()),
                Some(Route::from_nav_entry(entry)),
                "{}",
                entry.id()
            );
        }
        assert_eq!(Route::parse_cli_route("not_a_page"), None);
    }
}
