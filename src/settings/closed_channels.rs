//! Файл: settings/closed_channels.rs
//! Что делает: решения 627, 670 — каналы закрытой отправки обменов Ethereum (строители блоков): список id, «уходит ли обмен площадки
//! только строителям» и «готов ли строитель к покупке и к продаже» (считается при записи настройки, читается одним обращением).
//! Кто вызывает: core/{restart_buy, private_buy_gate, closed_wait, withdraw_block}.rs, trade_path.rs, settings/snapshot.rs (count),
//! venues/bsc_dex/closed/{builders, cycle}.rs (way; тест равенства списков). От чего зависит: evm_profiles.rs, store.rs, snapshot.rs.
//! Настройки: channel.enabled, channel.url, channel.off_for_buys, channel.off_for_sells [строитель]; send.private_miss_max,
//! send.private_miss_pause_s [площадка].

use super::evm_profiles::{ETHEREUM_MAINNET, profile};
use super::snapshot::Values;
pub use super::snapshot::Way;
use super::{scope::Scope, store::Store};
use serde_json::Value;

/// Строители (venues/bsc_dex/closed/builders.rs ALL, в том же порядке).
pub const IDS: [&str; 5] = ["eth_titan", "eth_buildernet", "eth_quasar", "eth_eureka", "eth_bombora"];

/// Без них закрытая покупка не готова: предел невходов подряд и пауза после него.
pub const LIMITS: [&str; 2] = ["send.private_miss_max", "send.private_miss_pause_s"];

/// Площадка сети Ethereum: обмен на ней уходит только строителям (решение 670). Настроек не читает. Ошибок нет.
pub fn only(venue: &str) -> bool {
    profile(venue).is_some_and(|p| p.evm_chain_id == ETHEREUM_MAINNET)
}

/// Есть ли готовый строитель: включён, адрес задан, защитой для этой цели не закрыт; покупке нужны ещё пределы невходов. То же правило
/// у адаптера (closed/builders.rs lane_for).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ready {
    pub buys: bool,
    pub sells: bool,
}

/// Готовность по значениям настроек — считается при их записи. Ошибок нет.
pub(super) fn count(v: &Values) -> Ready {
    let limits = LIMITS.iter().all(|n| v.named(n).next().is_some());
    let mut out = Ready::default();
    for id in IDS {
        let s = Scope::Channel(id.into());
        let way = v.way(&s);
        if way.enabled == Some(true) && v.get("channel.url", &s).and_then(|u| u.as_str()).is_some_and(|u| !u.is_empty()) {
            out.sells |= !way.off_for_sells;
            out.buys |= limits && !way.off_for_buys;
        }
    }
    out
}

/// Готов ли строитель к продаже. Одно чтение снимка. Ошибок нет.
pub fn sells_ready(s: &Store) -> bool {
    s.cache.load().ready().sells
}

/// Отсев покупки: значение настройки монеты `name` и готов ли строитель к покупке — одним чтением снимка, как раньше одно значение.
/// Ошибок нет.
pub fn purchase(s: &Store, name: &str, coin: &str) -> (Option<Value>, bool) {
    let v = s.cache.load();
    (v.get(name, &Scope::Coin(coin.into())).cloned(), v.ready().buys)
}

/// Задана ли настройка монеты `name` для монеты `coin`: своя, по прежнему тикеру или общая. Одно чтение снимка — столько же, сколько
/// тратит первое обращение обычного чтения; «нет» заменяет его целиком. Ошибок нет.
pub fn marked(s: &Store, name: &str, coin: &str) -> bool {
    let v = s.cache.load();
    let mut all = v.named(name).map(|(k, _)| k).peekable();
    if all.peek().is_none() {
        return false;
    }
    let old = s.coin_aliases().tickers(coin);
    all.any(|k| !matches!(k, Scope::Coin(id) if id != coin && !old.contains(id)))
}

/// Канал `scope` глазами покупок и кругов — одно чтение снимка настроек (snapshot.rs Way). Ошибок нет.
pub fn way(s: &Store, scope: &Scope) -> Way {
    s.cache.load().way(scope)
}
