//! Файл: venues/bsc_dex/pools/kind_chain.rs
//! Что делает: сеть, в которой факты вида DEX (код контрактов, реестр, правило комиссии) сверены, — по справочнику
//! развёртываний первого запуска config/first_run_dex.json (поля `chain_id` и `settings."dex.kind"` записи; тот же
//! встроенный справочник читает экран «Первый запуск», api/first_run_dex.rs). Вместо зашитых номеров сетей в коде
//! пулов (аудит f9c83908, п. 8): сеть площадки (dex.evm_chain_id, Ctx::chain_id) сверяется со списком сетей, где в
//! справочнике есть развёртывание вида. Решение 585 (критика М3): строка с пометкой UNVERIFIED в `source` (адрес не из
//! официального источника протокола) сеть не сверяет — вид в этой сети не проходит, пока узел не подтвердит адрес.
//! Кто вызывает: pools/{quickswap_plugin, safeswap_trade, families, bunnyswap, antfarm, antfarm_capacity,
//! antfarm_profile, brokerbot, bundles, degenswap, empire, ammalgam, ammalgam_step, ethervista_reserve}.rs.
//! От чего зависит: ctx_chain.rs (chain_id), config/first_run_dex.json (встроен при сборке).
//! Настройки: dex.evm_chain_id [площадка DEX] (читается через Ctx::chain_id).

use std::sync::OnceLock;

use serde_json::Value;

use super::super::ctx::Ctx;

/// Пометка строки справочника с адресом не из официального источника (config/first_run_dex.json, поле source).
pub const UNVERIFIED: &str = "требует проверки узлом";

/// Пары (dex.kind, chain_id) записей справочника без пометки UNVERIFIED. Повреждённый справочник — пусто (ни одна сеть не сверена:
/// проверка вида не проходит, как при чужой сети). Ошибок нет.
fn rows() -> &'static [(String, u64)] {
    static ROWS: OnceLock<Vec<(String, u64)>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let all: Value =
            serde_json::from_str(include_str!("../../../../config/first_run_dex.json"))
                .unwrap_or(Value::Null);
        all.as_array()
            .into_iter()
            .flatten()
            .filter(|e| !e["source"].as_str().is_some_and(|s| s.contains(UNVERIFIED)))
            .filter_map(|e| {
                let kind = e["settings"]["dex.kind"].as_str()?;
                Some((kind.to_string(), e["chain_id"].as_u64()?))
            })
            .collect()
    })
}

/// Что делает: сети (chainId), где в справочнике есть развёртывание любого из видов. Принимает: виды (значения
/// dex.kind). Возвращает: список без повторов. Ошибок нет.
pub fn chains(kinds: &[&str]) -> Vec<u64> {
    let mut out: Vec<u64> = rows()
        .iter()
        .filter(|(k, _)| kinds.contains(&k.as_str()))
        .map(|(_, c)| *c)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Что делает: сеть площадки (dex.evm_chain_id) — одна из сетей справочника для видов `kinds`. Принимает: окружение,
/// виды. Возвращает: да/нет (сеть не задана — нет). Ошибок нет.
pub fn listed(ctx: &Ctx, kinds: &[&str]) -> bool {
    // Без выделения памяти: путь котировки (ammalgam_step.rs graph_target — fits_ok) спрашивает на каждый шаг.
    ctx.chain_id().is_some_and(|id| {
        rows()
            .iter()
            .any(|(k, c)| *c == id && kinds.contains(&k.as_str()))
    })
}

/// Что делает: причина отказа для текста ошибки или журнала, когда сеть площадки не из справочника вида (аудит пулов
/// Base/Ethereum, fix3: «X есть только в сети Y»). Принимает: окружение, название протокола, виды. Возвращает: None —
/// сеть из справочника (listed); Some — «X сверен только в сети ethereum (chainId 1) по config/first_run_dex.json; у
/// площадки P chainId M» (сеть не задана — «chainId не известен (dex.evm_chain_id)»). Ошибок нет.
pub fn refusal(ctx: &Ctx, protocol: &str, kinds: &[&str]) -> Option<String> {
    if listed(ctx, kinds) {
        return None;
    }
    let nets: Vec<String> = chains(kinds)
        .into_iter()
        .map(|id| {
            let name = crate::settings::evm_profiles::by_chain_id(id).map_or("—", |p| p.chain);
            format!("{name} (chainId {id})")
        })
        .collect();
    let nets = if nets.is_empty() {
        "ни одной сети".to_string()
    } else {
        nets.join(", ")
    };
    let have = match ctx.chain_id() {
        Some(id) => format!("chainId {id}"),
        None => format!("chainId не известен ({})", super::super::ctx_chain::NAME),
    };
    Some(format!(
        "{protocol} сверен только в сети {nets} по config/first_run_dex.json; у площадки {} {have}",
        ctx.place.id
    ))
}
