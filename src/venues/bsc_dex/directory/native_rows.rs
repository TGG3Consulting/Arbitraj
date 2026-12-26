//! Файл: venues/bsc_dex/directory/native_rows.rs
//! Что делает: решение 584, дополнение И (Н-И2) — строки справочника индексатора со встречной нативной монетой (адрес 0x0 —
//! так индексатор отдаёт BNB у пулов Infinity): область DEX строки (indexer_ids) определяется ДО проверки встречной, и
//! только у DEX, которой это разрешено (wrapped_of(ключ области) = обёртка — Uniswap V4 и Infinity с dex.v4_native_exec, Ekubo;
//! решает вызывающий pools/index_pass.rs), 0x0 считается обёрткой: строка нужна подписке, если обёртка — встречная (quotes).
//! В строке 0x0 заменён обёрткой, dex_id — ключ области (как bound_rows). Прочие строки и DEX без разрешения — не
//! трогаются (живой BSC без включателя — справочник прежний). Тот же предикат показа — directory/view.rs (native_shown).
//! Кто вызывает: pools/index_pass.rs (pass), directory/view.rs.
//! От чего зависит: directory/{mod, gt_parse}.rs, settings/indexer_id.rs (Bindings::scope).
//! Настройки: нет (разрешение — функция вызывающего).

use alloy_primitives::Address;

use super::gt_parse::IndexedPool;
use super::{Directory, is_native};

impl Directory {
    /// Что делает: строки со встречной 0x0 у разрешённых DEX (см. шапку). Принимает: wrapped_of — обёртка по ключу
    /// области DEX (None — нативные строки этой DEX не берутся). Возвращает: (монета, строка с обёрткой вместо 0x0).
    /// Ошибок нет.
    pub fn native_rows(&self, wrapped_of: impl Fn(&str) -> Option<Address>) -> Vec<(Address, IndexedPool)> {
        let s = self.snap.read().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        for (token, t) in &s.tokens {
            for p in t.pools.iter().filter(|p| is_native(*token, p)) {
                let Ok(key) = s.indexer_ids.scope(&p.dex_id) else {
                    continue;
                };
                let Some(w) = wrapped_of(key).filter(|w| *w != *token && s.quotes.contains(w)) else {
                    continue;
                };
                let mut row = p.clone();
                row.dex_id = key.to_string();
                if row.base.is_zero() {
                    row.base = w;
                } else {
                    row.quote = w;
                }
                out.push((*token, row));
            }
        }
        out
    }
}
