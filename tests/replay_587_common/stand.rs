//! Файл: tests/replay_587_common/stand.rs
//! Что делает: ядро с площадками записи BingX → DEX для сквозных тестов решений 587 и 588: настройки — ДО запуска ядра
//! (изменение настройки после запуска ставит фоновую пересборку справочников, core/rebuild.rs, и она затирает записанные),
//! затем виды площадок, сети BingX и адрес USDT из записи (tests/usdt277_common), налоги USDT.
//! Кто вызывает: tests/core_sold_transfer_587.rs, core_partial_choose_588.rs (модулем по пути).
//! От чего зависит: tests/usdt_return_common (start_with), tests/usdt277_common.

use std::sync::Arc;

use arb::core::Core;
use arb::gateway::contract::VenueKind;
use arb::settings::value::Scope;
use serde_json::{Value, json};

use crate::replay_587_common::{Replay, Tape};
use crate::usdt277_common::{USDT, apply, bingx_usdt, usdt_check, v};

/// Ядро: общие настройки обеих площадок и свои `extra` (площадка или None — вся система, имя, значение). Возвращает ядро и
/// площадки (BingX, DEX) с их записями.
pub async fn stand(
    start: impl AsyncFnOnce(Vec<(&'static str, Scope, Value)>) -> Core,
    extra: Vec<(Option<&str>, &'static str, Value)>,
    tapes: (Tape, Tape),
) -> (Core, Replay, Replay) {
    let at = |id: Option<&str>| id.map_or(Scope::Global, |x| Scope::Venue(x.into()));
    let mut set = vec![];
    for id in ["bingx", "bsc_dex"] {
        set.push(("venue.quote_asset", at(Some(id)), json!("USDT")));
        set.push(("venue.bsc_network", at(Some(id)), json!("BEP20")));
        set.push(("venue.status_poll_ms", at(Some(id)), json!(20)));
        // Включена — пересборка берёт адрес USDT из её записанных сетей, а не пишет «адреса нет».
        set.push(("venue.enabled", at(Some(id)), json!(true)));
    }
    set.push(("transfer.credit_amount_tolerance_pct", at(Some("bsc_dex")), json!("0")));
    set.extend(extra.into_iter().map(|(id, name, val)| (name, at(id), val)));
    let core = start(set).await;
    let cex = Replay::new("bingx", VenueKind::Cex, tapes.0);
    let dex = Replay::new("bsc_dex", VenueKind::Dex, tapes.1);
    core.inner.deps.gw.register(Arc::new(cex.clone())).await;
    core.inner.deps.gw.register(Arc::new(dex.clone())).await;
    *core.inner.kinds.write().unwrap() = vec![(v("bingx"), VenueKind::Cex), (v("bsc_dex"), VenueKind::Dex)];
    core.inner.networks.write().unwrap().insert(v("bingx"), Arc::new(bingx_usdt().0));
    // Пересборка, поставленная задачами запуска ядра, проходит до записанных справочников теста, а не поверх них.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    *core.inner.usdt.write().unwrap() = Ok(USDT);
    apply(&core, usdt_check());
    (core, cex, dex)
}
