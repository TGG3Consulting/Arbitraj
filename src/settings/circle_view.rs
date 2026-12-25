//! Файл: settings/circle_view.rs
//! Что делает: решение 667 — взгляд кругов DEX ↔ DEX на настройки: у общих с биржами цифр (подбор объёма, допуск, чаевые, пределы
//! ошибок и пауз) сначала значение пары «DEX ↔ DEX», а если его нет — прежняя цепочка (монета → площадка → вся
//! система). Биржевая торговля читает обычное хранилище и значений пары не видит: сменить цифру кругам можно, не меняя её.
//! Имена — те, у которых в каталоге среди типов направлений только «DEX ↔ DEX» (settings/catalog/mod.rs DIR_CIRCLE): прежние
//! настройки пары (money.max_per_trade_usd и другие) читаются там же, где читались, и взгляд их не касается.
//! Глубины пулов (dex.depth_band_pct, dex.min_pool_liquidity_usd) здесь нет: глубина пула рынка одна на обе торговли
//! (pools/registry_peer.rs depth_r), своя цифра кругов переписывала бы её и биржам.
//! Копия дешёвая: те же значения, та же рассылка, то же поколение; менять настройки через неё можно как обычно.
//! Кто вызывает: core/cycle_{plan, errors, pause}.rs, core/proceeds_{cfg, pause}.rs, core/circle_total.rs, venues/bsc_dex
//! (parts_universe.rs, universe_link.rs, cycle_parts.rs — окружения кругов и вселенной), settings/store.rs resolve.
//! От чего зависит: store.rs, venue_dir.rs, catalog. Настройки: читает любые из DIR_CIRCLE.

use std::sync::LazyLock;

use serde_json::Value;

use super::scope::Scope;
use super::store::Store;
use super::venue_dir::DirKind;

/// Область «DEX ↔ DEX» — одна на все площадки DEX (venue_dir.rs id).
static PAIR: LazyLock<Scope> = LazyLock::new(|| Scope::VenueDir(DirKind::DexDex.key().to_string()));

/// Своё ли у кругов значение настройки: среди типов направлений каталога только «DEX ↔ DEX». Ошибок нет.
pub fn own(name: &str) -> bool {
    super::catalog::find(name).is_some_and(|d| matches!(d.dir_kinds, [DirKind::DexDex]))
}

impl Store {
    /// Те же настройки глазами кругов DEX ↔ DEX (см. шапку). Ошибок нет.
    pub fn circle(&self) -> Store {
        let mut copy = self.clone();
        copy.circle = true;
        copy
    }

    /// Это взгляд кругов. Ошибок нет.
    pub fn is_circle(&self) -> bool {
        self.circle
    }

    /// Значение пары «DEX ↔ DEX» без подстановки. None — не задано или настройка не из DIR_CIRCLE. Ошибок нет.
    pub fn circle_own(&self, name: &str) -> Option<Value> {
        self.get_exact(name, &PAIR).filter(|_| own(name))
    }

    /// Первый шаг чтения (store.rs resolve): у взгляда кругов — значение пары, у обычного хранилища — ничего. Ошибок нет.
    pub(super) fn circle_first(&self, name: &str) -> Option<Value> {
        if self.circle { self.circle_own(name) } else { None }
    }
}
