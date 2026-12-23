//! Файл: venues/bsc_dex/check/state_facts.rs
//! Что делает: факты пула из проверок (PoolFacts) и налоги монеты в пуле (PoolTaxes) — вынесено из check/state.rs без
//! изменений (решение 583, критика реализации В3: старые большие файлы — нетто не больше прежнего); пути прежние —
//! check/state.rs `pub use`. Решение 583 (A): поле origin — откуда газ и налоги (check/facts_use.rs).
//! Кто вызывает: check/state.rs (Checks) и все читатели фактов пула.
//! От чего зависит: core/types (PoolCheck, Side), check/quoter_sides.rs, check/facts_use.rs (Origin).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{PoolCheck, Side};

/// Налоги монеты пула (Entry.coin), измеренные пробным обменом ИМЕННО в этом пуле (решение 146, check/probe.rs): у
/// токенов с налогом «только при обмене через зарегистрированные пулы» (живой случай FLOKI 04.11: продажи на 0,30 %
/// хуже плана при налоге монеты 0) налог зависит от пула.
#[derive(Debug, Clone, PartialEq)]
pub struct PoolTaxes {
    /// Положительное измерение относится только к одной неделимой акции.
    pub one_share_only:bool,
    /// Налог покупки, %: (ответ квотера − пришло монет) / ответ квотера.
    pub buy_pct: Decimal,
    /// Налог продажи, %: (ответ квотера на продажу − пришло встречного токена) / ответ квотера. None — НЕ ИЗМЕРЕН
    /// (продажа пробы откатилась или квотер не ответил) — это не 0: пул по продаже не используется.
    pub sell_pct: Option<Decimal>,
    /// Налог простого перевода на пустой адрес, % (от пула не зависит).
    pub transfer_pct: Decimal,
}

impl PoolTaxes {
    /// Налог нужной стороны (покупка / продажа монеты пула). None — не измерен. Ошибок нет.
    pub fn side(&self, side: Side) -> Option<Decimal> {
        match side {
            Side::Buy => Some(self.buy_pct),
            Side::Sell => self.sell_pct,
        }
    }
}

/// Факты о пуле из проверок.
#[derive(Debug, Clone, Default)]
pub struct PoolFacts {
    /// Газ обмена расчётная монета площадки (venue.quote_asset) → монета (gasUsed пробного обмена).
    pub gas_buy: Option<u64>,
    /// Газ обмена монета → расчётная монета площадки.
    pub gas_sell: Option<u64>,
    /// Газ разрешений (ERC-20 approve на Permit2 + Permit2.approve) для покупки (расчётная монета) и продажи (монета) —
    /// тратится, только если разрешения ещё нет (решение 35: «газ approve, первый раз на монету»).
    pub gas_approve_buy: Option<u64>,
    pub gas_approve_sell: Option<u64>,
    /// Влияние крючка (только V4 группы B/C).
    pub hook: Option<PoolCheck>,
    /// Проверка крючка не прошла из-за незаданной настройки — её имя (из ошибки хранилища): проверка повторяется при
    /// задании именно её (решение 75).
    pub hook_wait: Option<String>,
    /// Решение 335 (ревью, Н2/Н3): последнее влияние крючка, измеренное НА БЛОКЕ (номер H и итог) — проба на одном
    /// блоке (цикл крючков и проба перед сделкой, решение «335 (В1)») и перемер перед паузой (hooks.reprobe_before_pause); check/hook_store.rs.
    pub hook_head: Option<(u64, PoolCheck)>,
    /// Сверка с квотером по сторонам (решение 73, quoter_sides.rs): у каждой — None (ещё не было или сторона мелкая)
    /// или Some(Err) — расхождение больше допуска (причина).
    pub quoter: super::quoter_sides::QuoterSides,
    /// Нативная монета (решение 62, check/native_probe.rs): газ обёртки сверх обмена токеном — (покупка с
    /// UNWRAP_WETH, продажа с WRAP_ETH); None — не мерился; Some(Err) — проба не прошла (причина).
    pub wrap_gas: Option<Result<(u64, u64), String>>,
    /// Налоги монеты в этом пуле (решение 146, check/taxes.rs): пишутся по каждой удачной пробе пула; None — проба
    /// пула ещё не прошла (или пробный обмен в пуле откатился) — пул в котировку не идёт (quote/select.rs).
    pub taxes: Option<PoolTaxes>,
    /// Решение 583 (A): откуда газ и налоги — свежая проба или факт с диска (check/facts_use.rs Origin); None — нет факта.
    pub origin: Option<super::facts_use::Origin>,
    /// Решение 597: последний неудачный итог пробы (check/probe_fail.rs) — откаты подряд или «нет пути»; None — не было.
    pub probe_fail: Option<super::probe_fail::ProbeFail>,
}
