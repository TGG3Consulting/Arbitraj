//! Файл: venues/bsc_dex/quote/ladder_only.rs
//! Что делает: решение 605 — признак семейства «вид с лесенкой без своей цены»: загрузчик (pools/launch_ladder.rs) кладёт
//! в OraclePmm ответы официального квотера, а поля price у вида нет (load_metric::state(…, Some(0), …) → price = 0).
//! До решения emptiness.rs требовал price ≠ 0 («пустой пул (ликвидность 0)» при полной лесенке), а depth_band.rs не знал
//! пары «PoolKind::Cl + OraclePmm» («вид пула и состояние не совпадают») — виды launch_* не котировались никогда.
//! Пуст такой пул — пауза, не feasible или обе лесенки пусты (как у basestonk, aqua и видов wallet_quoter).
//! Решение 585 ч. 4: то же у оракульных AMM (nabla_module, brownfi_*) — лесенка модуля (pools/oracle_read.rs).
//! launch_basestonk — своя, прежняя ветка во всех местах: сюда не входит (поведение прежних видов не меняется).
//! Кто вызывает: quote/{emptiness, depth_band, spot, breaks_pool}.rs. От чего зависит: pools/family_variant.rs.
//! Настроек нет.

use super::super::pools::family_variant::Variant;

/// Вид с лесенкой ответов квотера без своей цены (см. шапку). Ошибок нет.
pub(super) fn on(v: Variant) -> bool {
    (v.launch() && !v.basestonk()) || v.oracle_amm()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::catalog::dex::DEX_KINDS;
    use crate::venues::bsc_dex::pools::family_variant;

    /// Признак — ровно виды launch_* (кроме basestonk), angstrom_l1, alphix_v4 и оракульные AMM; прочие виды каталога — прежние ветки.
    #[test]
    fn only_launch_ladders() {
        let got: Vec<_> = DEX_KINDS.iter().copied().filter(|k| on(family_variant::of(k))).collect();
        for k in &got {
            assert!((k.starts_with("launch_") && *k != "launch_basestonk") || ["angstrom_l1", "alphix_v4", "nabla_module", "brownfi_v2_module", "brownfi_v3_module"].contains(k), "{k}");
        }
        for k in ["launch_umia", "launch_doppler", "launch_index", "launch_o1", "launch_o1_wrapped", "launch_baseline"] {
            assert!(got.contains(&k), "{k}");
        }
    }
}
