//! Reactive 8-slice `UiStore` GPUI `Global` + demand-driven 1-second `ClockSlice` (`ADR-0006`).

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, AppContext, Context, Entity, Global};
use warmon_app::{
    AlertsState, AppHandle, CatalogState, ConfigState, InventoryState, MarketState, RunsState,
    SliceUpdate, TelemetryState, WorldState,
};

macro_rules! define_slice {
    ($name:ident, $state_ty:ty) => {
        pub struct $name {
            snapshot: Arc<$state_ty>,
        }

        impl $name {
            pub fn new(initial: Arc<$state_ty>) -> Self {
                Self { snapshot: initial }
            }

            pub fn snapshot(&self) -> &Arc<$state_ty> {
                &self.snapshot
            }

            pub fn set(&mut self, next: Arc<$state_ty>, cx: &mut Context<Self>) {
                self.snapshot = next;
                cx.notify();
            }
        }
    };
}

define_slice!(InventorySlice, InventoryState);
define_slice!(MarketSlice, MarketState);
define_slice!(WorldSlice, WorldState);
define_slice!(TelemetrySlice, TelemetryState);
define_slice!(RunsSlice, RunsState);
define_slice!(CatalogSlice, CatalogState);
define_slice!(AlertsSlice, AlertsState);
define_slice!(ConfigSlice, ConfigState);

/// Isolated demand-driven 1-second clock slice (`ADR-0006`).
///
/// Only ticks when `observer_count > 0` so dense views (Inventory, Market, Wiki) never re-render
/// every second; only tiny countdown leaf nodes subscribe.
pub struct ClockSlice {
    now_epoch_sec: u64,
    observer_count: usize,
    tick_loop_running: bool,
}

impl ClockSlice {
    pub fn new() -> Self {
        Self {
            now_epoch_sec: current_epoch_sec(),
            observer_count: 0,
            tick_loop_running: false,
        }
    }

    pub fn now_epoch_sec(&self) -> u64 {
        if self.observer_count == 0 {
            current_epoch_sec()
        } else {
            self.now_epoch_sec
        }
    }

    pub fn observer_count(&self) -> usize {
        self.observer_count
    }

    pub fn is_ticking(&self) -> bool {
        self.observer_count > 0
    }

    /// Register a visible countdown observer; starts the 1 s loop on `0 -> 1`.
    pub fn subscribe(&mut self, cx: &mut Context<Self>) {
        self.observer_count = self.observer_count.saturating_add(1);
        self.now_epoch_sec = current_epoch_sec();
        if !self.tick_loop_running {
            self.tick_loop_running = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let keep_going = this
                        .update(cx, |clock, cx| {
                            if clock.observer_count == 0 {
                                clock.tick_loop_running = false;
                                return false;
                            }
                            clock.now_epoch_sec = current_epoch_sec();
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Unregister a countdown observer; stops the 1 s loop cleanly when count hits `0`.
    pub fn unsubscribe(&mut self) {
        self.observer_count = self.observer_count.saturating_sub(1);
        if self.observer_count == 0 {
            self.tick_loop_running = false;
        }
    }

    /// Manually advance timestamp in tests.
    pub fn set_epoch_sec(&mut self, sec: u64, cx: &mut Context<Self>) {
        self.now_epoch_sec = sec;
        cx.notify();
    }
}

impl Default for ClockSlice {
    fn default() -> Self {
        Self::new()
    }
}

/// Global reactive store holding 8 independent domain slices + isolated `ClockSlice`.
#[derive(Clone)]
pub struct UiStore {
    pub app: Arc<AppHandle>,
    pub inventory: Entity<InventorySlice>,
    pub market: Entity<MarketSlice>,
    pub world: Entity<WorldSlice>,
    pub telemetry: Entity<TelemetrySlice>,
    pub runs: Entity<RunsSlice>,
    pub catalog: Entity<CatalogSlice>,
    pub alerts: Entity<AlertsSlice>,
    pub config: Entity<ConfigSlice>,
    pub clock: Entity<ClockSlice>,
}

impl Global for UiStore {}

impl UiStore {
    /// Construct the 8 domain slices + `ClockSlice` and register `UiStore` as a GPUI `Global`
    /// without starting the cross-thread Tokio bridge (used by deterministic `#[gpui::test]` tests).
    pub fn init_entities(app: &Arc<AppHandle>, cx: &mut App) -> Self {
        let slices = app.slices();
        let inventory = cx.new(|_| InventorySlice::new(slices.inventory.borrow().clone()));
        let market = cx.new(|_| MarketSlice::new(slices.market.borrow().clone()));
        let world = cx.new(|_| WorldSlice::new(slices.world.borrow().clone()));
        let telemetry = cx.new(|_| TelemetrySlice::new(slices.telemetry.borrow().clone()));
        let runs = cx.new(|_| RunsSlice::new(slices.runs.borrow().clone()));
        let catalog = cx.new(|_| CatalogSlice::new(slices.catalog.borrow().clone()));
        let alerts = cx.new(|_| AlertsSlice::new(slices.alerts.borrow().clone()));
        let config = cx.new(|_| ConfigSlice::new(slices.config.borrow().clone()));
        let clock = cx.new(|_| ClockSlice::new());

        let store = Self {
            app: Arc::clone(app),
            inventory,
            market,
            world,
            telemetry,
            runs,
            catalog,
            alerts,
            config,
            clock,
        };
        cx.set_global(store.clone());
        store
    }

    /// Construct `UiStore` from `AppHandle`, install as a GPUI `Global`, and spawn the single
    /// foreground bridge bridging `tokio::sync::watch` snapshots into targeted slice `cx.notify()`.
    pub fn init(app: &Arc<AppHandle>, cx: &mut App) -> Self {
        let store = Self::init_entities(app, cx);
        let inventory = store.inventory.clone();
        let market = store.market.clone();
        let world = store.world.clone();
        let telemetry = store.telemetry.clone();
        let runs = store.runs.clone();
        let catalog = store.catalog.clone();
        let alerts = store.alerts.clone();
        let config = store.config.clone();

        // Forward watch updates from `warmon-app` (Tokio) -> GPUI foreground executor via one channel.
        let bridge_rx = app.subscribe_slice_updates();

        cx.spawn(async move |cx| {
            while let Ok(update) = bridge_rx.recv().await {
                cx.update(|cx| match update {
                    SliceUpdate::Inventory(s) => inventory.update(cx, |e, cx| e.set(s, cx)),
                    SliceUpdate::Market(s) => market.update(cx, |e, cx| e.set(s, cx)),
                    SliceUpdate::World(s) => world.update(cx, |e, cx| e.set(s, cx)),
                    SliceUpdate::Telemetry(s) => telemetry.update(cx, |e, cx| e.set(s, cx)),
                    SliceUpdate::Runs(s) => runs.update(cx, |e, cx| e.set(s, cx)),
                    SliceUpdate::Catalog(s) => catalog.update(cx, |e, cx| e.set(s, cx)),
                    SliceUpdate::Alerts(s) => alerts.update(cx, |e, cx| e.set(s, cx)),
                    SliceUpdate::Config(s) => config.update(cx, |e, cx| e.set(s, cx)),
                });
            }
        })
        .detach();

        store
    }
}

fn current_epoch_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use warmon_app::AppBootConfig;

    #[gpui::test]
    fn ui_store_isolates_slice_notifications_and_ref_counts_clock(cx: &mut gpui::TestAppContext) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let app = Arc::new(
            AppHandle::boot_headless(&AppBootConfig {
                data_dir: tmp.path().to_path_buf(),
                safe_mode: false,
            })
            .expect("boot headless"),
        );

        let world_hits = Arc::new(AtomicUsize::new(0));
        let inv_hits = Arc::new(AtomicUsize::new(0));
        let w_hits = Arc::clone(&world_hits);
        let i_hits = Arc::clone(&inv_hits);

        let store = cx.update(|cx| {
            let store = UiStore::init_entities(&app, cx);
            cx.observe(&store.world, move |_, _| {
                w_hits.fetch_add(1, Ordering::SeqCst);
            })
            .detach();
            cx.observe(&store.inventory, move |_, _| {
                i_hits.fetch_add(1, Ordering::SeqCst);
            })
            .detach();
            store
        });

        // Mutating WorldSlice wakes ONLY WorldSlice observers, never InventorySlice.
        cx.update(|cx| {
            let next = Arc::new(WorldState::default());
            store.world.update(cx, |w, cx| w.set(next, cx));
        });
        assert_eq!(world_hits.load(Ordering::SeqCst), 1);
        assert_eq!(inv_hits.load(Ordering::SeqCst), 0);

        // Demand-driven ClockSlice ref-counting: 0 -> 1 -> 2 -> 1 -> 0.
        cx.update(|cx| {
            assert!(!store.clock.read(cx).is_ticking());
            store.clock.update(cx, ClockSlice::subscribe);
            assert_eq!(store.clock.read(cx).observer_count(), 1);
            assert!(store.clock.read(cx).is_ticking());
            store.clock.update(cx, ClockSlice::subscribe);
            assert_eq!(store.clock.read(cx).observer_count(), 2);
            store.clock.update(cx, |c, _| c.unsubscribe());
            assert_eq!(store.clock.read(cx).observer_count(), 1);
            store.clock.update(cx, |c, _| c.unsubscribe());
            assert_eq!(store.clock.read(cx).observer_count(), 0);
            assert!(!store.clock.read(cx).is_ticking());
        });

        app.dispatch(warmon_app::AppCommand::Shutdown);
    }
}
