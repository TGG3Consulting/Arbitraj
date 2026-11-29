//! Спотовый AMM Ryze. EIP‑712 и выплаты собственному кошельку сверяются с исполненной заявкой в batch.
// Домен EIP-712 размещённого Ryze MultiHopRouter на Base Mainnet.
// https://documentation.ryze.pro/abi/amm/MultiHopRouter.json
// Аудит settle-node п. 5: chainId — из профиля сети Base (profile_chain.rs, settings/evm_profiles.rs), не числом.
const CHAIN_ID: u64 = super::profile_chain::BASE;

pub(crate) mod book;
mod budget;
mod budget_window;
mod declined;
pub(crate) mod chain;
pub(crate) mod deployment;
pub(crate) mod execute;
pub mod fill;
pub mod http;
pub mod ledger;
pub(crate) mod market;
pub mod price;
mod preflight;
pub(crate) mod recovery;
pub(crate) mod routing;
mod result;
mod other;
mod settled;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod relay_tests;
#[cfg(test)]
mod price_tests;
#[cfg(test)]
mod service_tests;
#[cfg(test)]
mod quote_replay_tests;
#[cfg(test)]
mod result_tests;
#[cfg(test)]
mod router_budget_tests;
pub(crate) mod tokens;
pub mod wire;

/// Что делает: часть «Проверить подключение» площадки DEX для Ryze (аудит RFQ п.18): при включённом Ryze — сверка
/// ryze.books_interval_ms с ryze.quote_age_ms. Книга индикативных цен (book.rs) опрашивается раз в
/// books_interval_ms, а уровни живут quote_age_ms: при интервале больше срока книга между опросами пустеет и сигнала
/// Ryze нет; без books_interval_ms книги и сигнала нет совсем. Принимает: окружение. Возвращает: None — Ryze не
/// включён на этой площадке; Some(текст) — состояние (предупреждение — текстом, на «Подключено» не влияет).
pub(crate) fn connection(ctx: &super::ctx::Ctx) -> Option<String> {
    if ctx.chain_id() != Some(CHAIN_ID) || !ctx.flag("ryze.trading").unwrap_or(false) {
        return None;
    }
    let interval = ctx.int("ryze.books_interval_ms").ok().filter(|v| *v > 0);
    let age = ctx.int("ryze.quote_age_ms").ok().filter(|v| *v > 0);
    Some(match (interval, age) {
        (None, _) => "ПРЕДУПРЕЖДЕНИЕ — не задана ryze.books_interval_ms: индикативной книги и сигнала Ryze нет".into(),
        (Some(i), Some(a)) if i > a => format!(
            "ПРЕДУПРЕЖДЕНИЕ — ryze.books_interval_ms = {i} мс больше ryze.quote_age_ms = {a} мс: уровни книги устаревают до следующего опроса, сигнал Ryze пропадает между опросами"
        ),
        (Some(i), Some(a)) => format!("книга раз в {i} мс, уровни живут {a} мс"),
        (Some(i), None) => format!("книга раз в {i} мс; ryze.quote_age_ms не задана — котировки Ryze нет"),
    })
}
