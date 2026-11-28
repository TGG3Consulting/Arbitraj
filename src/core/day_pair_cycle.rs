//! Файл: core/day_pair_cycle.rs
//! Что делает: пара итога дня и дневного лимита убытка у циклов DEX ↔ DEX — своя у каждой сети (аудит Base/Ethereum
//! 28.11.2026: убыток циклов BSC ставил на паузу циклы Base, а лимит читался у площадки DEX сети по умолчанию).
//! id пары: циклы площадки DEX сети по умолчанию — «dex_dex», как до аудита (правило решения 430: ключи сети по
//! умолчанию прежние — учёт дня, паузы и сбросы в SQLite переносить не нужно); циклы другой сети — «dex_dex:<сеть>»
//! («dex_dex:base»). Значение лимита — по-прежнему один набор на все циклы (область настроек «dex_dex», Тигран 09.11,
//! settings/venue_dir.rs), второй шаг чтения — площадка DEX этой сети, затем вся система.
//! Кто вызывает: core/day_pair.rs (разбор, подписи, площадка пары, пары площадки), core/drawdown_ledger.rs.
//! От чего зависит: core/chain.rs (сеть площадки DEX, площадка DEX сети), settings/venue_dir.rs (DirKind).
//! Настройки: dex.chain, dex.default_chain (через chain.rs).

use crate::core::types::{ChainId, VenueId};
use crate::settings::venue_dir::DirKind;

use super::engine::Core;

/// Что делает: id пары циклов площадки DEX. Принимает: ядро, площадку DEX. Возвращает: «dex_dex» у сети по умолчанию
/// (и когда сеть площадки не прочитать — как до аудита), иначе «dex_dex:<сеть>». Ошибок нет.
pub fn id_of(core: &Core, dex: &VenueId) -> String {
    match super::chain::tag_of_dex(core, dex) {
        Ok(Some(c)) => with_chain(&c),
        _ => DirKind::DexDex.key().to_string(),
    }
}

/// Что делает: id пары циклов сети (не по умолчанию). Принимает: сеть. Ошибок нет.
pub fn with_chain(c: &ChainId) -> String {
    format!("{}:{}", DirKind::DexDex.key(), c.0)
}

/// Что делает: сеть пары циклов. Принимает: id пары. Возвращает: Some(None) — «dex_dex» (сеть по умолчанию),
/// Some(Some(сеть)) — «dex_dex:<сеть>», None — не пара циклов. Ошибок нет.
pub fn chain_of(p: &str) -> Option<Option<&str>> {
    let key = DirKind::DexDex.key();
    if p == key {
        return Some(None);
    }
    p.strip_prefix(key)
        .and_then(|rest| rest.strip_prefix(':'))
        .filter(|c| !c.trim().is_empty() && !c.contains(':'))
        .map(Some)
}

/// Что делает: площадка DEX пары циклов (второй шаг чтения лимита, журнал, уведомления, площадка покупки просадки).
/// Принимает: ядро, сеть пары (None — сеть по умолчанию). Возвращает: площадку; None — DEX сети нет. Ошибок нет.
pub fn dex(core: &Core, chain: Option<&str>) -> Option<VenueId> {
    match chain {
        // Решение 430: DEX сети по умолчанию (бывшая «первая DEX»; одна DEX — она).
        None => super::chain::default_dex(core),
        Some(c) => super::chain::dex_of(
            &core.inner.deps.settings,
            &super::chain::dexes(core),
            Some(&ChainId(c.to_string())),
        )
        .ok(),
    }
}

/// Что делает: подпись пары циклов. Принимает: сеть пары. Возвращает: «DEX ↔ DEX» или «DEX ↔ DEX (base)». Ошибок нет.
pub fn label(chain: Option<&str>) -> String {
    match chain {
        None => "DEX ↔ DEX".into(),
        Some(c) => format!("DEX ↔ DEX ({c})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_chain_keeps_legacy_id_and_other_chain_is_separate() {
        assert_eq!(chain_of("dex_dex"), Some(None));
        assert_eq!(chain_of("dex_dex:base"), Some(Some("base")));
        assert_eq!(with_chain(&ChainId("base".into())), "dex_dex:base");
        assert_eq!(chain_of("dex_dex:"), None);
        assert_eq!(chain_of("bingx:cex_dex"), None);
        assert_eq!(chain_of("dex_dex:a:b"), None);
        assert_eq!(label(None), "DEX ↔ DEX");
        assert_eq!(label(Some("base")), "DEX ↔ DEX (base)");
    }

    /// Две площадки DEX (bsc — сеть по умолчанию, base): циклы BSC — прежняя пара «dex_dex» с площадкой bsc_dex, циклы
    /// Base — своя пара «dex_dex:base» с площадкой base_dex; значение лимита — общая область «dex_dex».
    #[tokio::test]
    async fn cycles_of_each_chain_have_own_pair_and_dex() {
        use crate::core::day_pair;
        use crate::core::engine::wr;
        use crate::core::types::{Asset, Direction};
        use crate::gateway::contract::VenueKind;
        use crate::settings::value::Scope;
        use serde_json::json;
        let path = std::env::temp_dir().join(format!(
            "arb-day-pair-cycle-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&path).unwrap();
        let core = crate::core::test_core::open(&path).await;
        let s = core.inner.deps.settings.clone();
        for (name, scope, value) in [
            ("dex.chain", Scope::Venue("bsc_dex".into()), json!("bsc")),
            ("dex.chain", Scope::Venue("base_dex".into()), json!("base")),
            ("dex.default_chain", Scope::Global, json!("bsc")),
        ] {
            s.set(name, scope, Some(value), "тест").await.unwrap();
        }
        *wr(&core.inner.kinds) = vec![
            (VenueId("bingx".into()), VenueKind::Cex),
            (VenueId("bsc_dex".into()), VenueKind::Dex),
            (VenueId("base_dex".into()), VenueKind::Dex),
        ];
        let cycle = |v: &str| Direction {
            asset: Asset {
                chain: None,
                ticker: "X".into(),
                contract: None,
            },
            buy_on: VenueId(v.into()),
            sell_on: VenueId(v.into()),
        };
        let bsc = day_pair::of_direction(&core, &cycle("bsc_dex"));
        let base = day_pair::of_direction(&core, &cycle("base_dex"));
        assert_eq!(bsc, "dex_dex");
        assert_eq!(base, "dex_dex:base");
        assert_eq!(
            day_pair::venue_or_dex(&core, &bsc).as_deref(),
            Some("bsc_dex")
        );
        assert_eq!(
            day_pair::venue_or_dex(&core, &base).as_deref(),
            Some("base_dex")
        );
        assert_eq!(day_pair::of_venue(&core, "base_dex"), vec![base.clone()]);
        assert!(day_pair::is_pair(&base));
        assert_eq!(day_pair::venue_of(&base), None);
        assert_eq!(day_pair::kind_of(&base), Some(DirKind::DexDex));
        assert_eq!(
            day_pair::venue_dir(&base).map(|vd| vd.scope()),
            day_pair::venue_dir("dex_dex").map(|vd| vd.scope())
        );
        let all = day_pair::all(&core);
        assert!(all.contains(&bsc) && all.contains(&base));
        // Лимит задан только у площадки base_dex — у пары циклов Base он есть, у пары BSC — нет.
        s.set(
            day_pair::SETTING,
            Scope::Venue("base_dex".into()),
            Some(json!("10")),
            "тест",
        )
        .await
        .unwrap();
        assert!(day_pair::is_set(&core, &base));
        assert!(!day_pair::is_set(&core, &bsc));
    }
}
