//! Файл: venues/bsc_dex/place_cash_tokens.rs (модуль resubscribe::place::place_cash_tokens)
//! Что делает: решение 579, этап 3 (nocex/design.md §2, §3 «Tokens П = касса»; суд по critique-impl3 В2) — запись
//! ненулевых токенов кассы (place_cash.rs) в Parts.tokens ТОЛЬКО под Subs.change — тем же замком, что подписка на рынок
//! (resubscribe.rs subscribe_locked → pools/market.rs:46 tokens.set) и переходы Площадки (place_tasks.rs): передача П → Р
//! не может пройти между проверкой режима и записью. Под замком режим проверяется заново: не П или идёт передача —
//! ничего не пишется (в режиме Р касса Parts.tokens не трогает — там список рынка).
//! Кто вызывает: place_cash.rs (шаг кассы).
//! От чего зависит: resubscribe.rs (Subs.change), parts.rs (Parts.place, Parts.tokens), place_cash.rs (place_tokens).
//! Настройки: нет.

use crate::venues::bsc_dex::parts::Parts;
use crate::venues::bsc_dex::parts_universe::Universe;

use super::super::Subs;

impl Subs {
    /// Что делает: Tokens П = касса под Subs.change (см. шапку). Принимает: состояние адаптера, вселенную. Ошибок нет.
    pub async fn place_cash_tokens(&self, p: &Parts, u: &Universe) {
        let _change = self.change.lock().await;
        if p.place.is_p() && !p.place.handing() {
            crate::venues::bsc_dex::place_cash::place_tokens(p, u);
        }
    }
}
