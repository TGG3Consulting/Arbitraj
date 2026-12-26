//! Файл: venues/bsc_dex/quote/ladder_only.rs
//! Что делает: решение 605 — признак семейства «вид с лесенкой без своей цены»: загрузчик (pools/launch_ladder.rs) кладёт
//! в OraclePmm ответы официального квотера, а поля price у вида нет (load_metric::state(…, Some(0), …) → price = 0).
//! До решения emptiness.rs требовал price ≠ 0 («пустой пул (ликвидность 0)» при полной лесенке), а depth_band.rs не знал
//! пары «PoolKind::Cl + OraclePmm» («вид пула и состояние не совпадают») — виды launch_* не котировались никогда.
//! Пуст такой пул — пауза, не feasible или обе лесенки пусты (как у basestonk, aqua и видов wallet_quoter).
//! Решение 585 ч. 4: то же у оракульных AMM (nabla_module, brownfi_*) — лесенка модуля (pools/oracle_read.rs).
//! Решение 687, дополнение: то же у Cypher V4 и Theorem (caller_algebra; pools/cypher_quotes.rs) — пулы с деньгами считались пустыми.
//! launch_basestonk — своя, прежняя ветка во всех местах: сюда не входит (поведение прежних видов не меняется).
//! unset — лесенки нет из-за настройки: причина её называет (раньше — «пустой пул»).
//! Кто вызывает: quote/{emptiness, depth_band, spot, breaks_pool}.rs (on), quote/select.rs (unset).
//! От чего зависит: pools/{family_variant, load_woo_ladder, ladder_counter}.rs.
//! Настройки: dex.pmm_ladder_usd, dex.pmm_ladder_counter [DEX], dex.settlement_contract [площадка DEX].

use super::super::ctx::Ctx;
use super::super::pools::family_variant::Variant;
use super::super::pools::registry::Entry;
use super::super::pools::{ladder_counter, load_woo_ladder};
use crate::core::types::PoolState;

/// Вид с лесенкой ответов квотера без своей цены (см. шапку). Ошибок нет.
pub(super) fn on(v: Variant) -> bool {
    (v.launch() && !v.basestonk()) || v.oracle_amm() || v.caller_algebra()
}

/// Почему у пула нет лесенки, если дело в настройке: не задана dex.pmm_ladder_usd; пара не с расчётной монетой, а
/// dex.pmm_ladder_counter не «да»; нет курса встречного токена. None — вид не этот, лесенка есть или причина в пуле.
pub(super) fn unset(ctx: &Ctx, e: &Entry) -> Option<String> {
    let PoolState::OraclePmm(d) = &e.pool.state else { return None };
    if !on(e.family.variant) || !d.ladder_quote_in.is_empty() || !d.ladder_base_in.is_empty() {
        return None;
    }
    let (id, a, b) = (e.family.id, e.pool.token0, e.pool.token1);
    if load_woo_ladder::usd(ctx, id).is_ok_and(|l| l.is_empty()) {
        return Some(format!("лесенка котировок не построена: не задана dex.pmm_ladder_usd у DEX {id}"));
    }
    let cash = ctx.addr("dex.settlement_contract").ok();
    if cash != Some(a) && cash != Some(b) && !ladder_counter::enabled(ctx, id) {
        return Some(format!("лесенка котировок не построена: пара не с расчётной монетой, нужна dex.pmm_ladder_counter = да у DEX {id}"));
    }
    ladder_counter::refused(ctx, id, e.usdt, e.usdt) // только встречный: курс самой монеты лесенке покупки не нужен
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::catalog::dex::DEX_KINDS;
    use crate::venues::bsc_dex::pools::family_variant;

    /// Признак — ровно виды launch_* (кроме basestonk), angstrom_l1, alphix_v4, оракульные AMM, Cypher и Theorem; прочие виды каталога — прежние ветки.
    #[test]
    fn only_launch_ladders() {
        let got: Vec<_> = DEX_KINDS.iter().copied().filter(|k| on(family_variant::of(k))).collect();
        for k in &got {
            assert!((k.starts_with("launch_") && *k != "launch_basestonk") || ["angstrom_l1", "alphix_v4", "nabla_module", "brownfi_v2_module", "brownfi_v3_module", "algebra_integral_cypher", "algebra_integral_theorem"].contains(k), "{k}");
        }
        for k in ["launch_umia", "launch_doppler", "launch_index", "launch_o1", "launch_o1_wrapped", "launch_baseline", "algebra_integral_cypher", "algebra_integral_theorem"] {
            assert!(got.contains(&k), "{k}");
        }
    }
}
