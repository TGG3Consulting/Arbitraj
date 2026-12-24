//! Файл: core/low_gas_read.rs
//! Что делает: чтения для уведомления «мало монеты газа» (решение 641, core/low_gas.rs): числа из текста отказа предпроверки,
//! остаток монеты газа кошелька с узла, запас площадки. Только фон: ни ордер, ни его отказ их не ждут.
//! Кто вызывает: core/low_gas.rs.
//! От чего зависит: precheck.rs (bnb_enough — вид текста, сверяет тест), gas_ticker.rs, gateway, settings.
//! Настройки: risk.min_bnb_balance, dex.gas_ticker [площадка DEX]; http.timeout_ms.

use std::time::Duration;

use rust_decimal::Decimal;

use crate::core::types::{DexAccountId, VenueId};
use crate::gateway::urgency::{Urgency, scope};
use crate::settings::read::At;

use super::engine::Core;

/// Числа отказа: остаток, как он показан, и газ сделки сверх запаса.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub have: String,
    pub need: Decimal,
}

/// Числа из текста отказа (precheck.rs bnb_enough). None — причина не про остаток. Ошибок нет.
pub fn parse(text: &str) -> Option<Hint> {
    let (head, tail) = text.split_once(" — меньше нужного ")?;
    let need = tail.split_once("газ сделки ")?.1.split(')').next()?.parse().ok()?;
    Some(Hint { have: head.split_whitespace().last()?.to_string(), need })
}

/// Остаток монеты газа кошелька с узла: один запрос, классом проверок: в фоновом классе он мог бы ждать минуты. Место в очереди
/// узла срока не имеет — кто держит полосу уведомлений, зовёт gas_soon. None — не прочитан. Ошибок нет.
pub async fn gas_of(core: &Core, v: &VenueId, wallet: &str) -> Option<Decimal> {
    let deps = &core.inner.deps;
    let gas = super::gas_ticker::at(&deps.settings, v).ok()?;
    let gw = deps.gw.get_as(v, Some(&DexAccountId(wallet.to_string()))).await.ok()?;
    let got = scope(Urgency::Check, gw.balance(&gas)).await.ok()?;
    Some(got.map_or(Decimal::ZERO, |x| x.free))
}

/// Как gas_of, но не дольше http.timeout_ms вместе с ожиданием места (641-1): полоса важных уведомлений стоит, пока ответа нет.
/// None — не прочитан или не уложился. Ошибок нет.
pub async fn gas_soon(core: &Core, v: &VenueId, wallet: &str) -> Option<Decimal> {
    let at = At { venue: Some(&v.0), coin: None };
    let ms = core.inner.deps.settings.integer("http.timeout_ms", at).ok()?;
    tokio::time::timeout(Duration::from_millis(ms), gas_of(core, v, wallet)).await.ok()?
}

/// Запас газа площадки. Ошибки: текст — не задан.
pub fn reserve(core: &Core, v: &VenueId) -> Result<Decimal, String> {
    let at = At { venue: Some(&v.0), coin: None };
    core.inner.deps.settings.decimal("risk.min_bnb_balance", at).map_err(|e| e.message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::human::qty;

    /// Разбор — по тексту самой предпроверки, с заголовком уведомления и без него.
    #[test]
    fn numbers_come_from_the_refusal_text() {
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        for (have, need) in [("0.005027", "0.00009539"), ("0", "0"), ("12.3456789", "0.01")] {
            let why = crate::core::precheck::bnb_enough("eth_dex", "ETH", d(have), d("100"), d(need)).unwrap_err();
            let want = Hint { have: qty(d(have)), need: d(need).normalize() };
            assert_eq!(parse(&why), Some(want.clone()), "{why}");
            assert_eq!(parse(&crate::notify::heads::low_gas_text("ETH", &why)), Some(want), "{why}");
        }
        assert_eq!(parse("eth_dex: балансы: узел не ответил"), None);
    }
}
