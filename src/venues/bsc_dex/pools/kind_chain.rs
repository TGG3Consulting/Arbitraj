//! Файл: venues/bsc_dex/pools/kind_chain.rs
//! Что делает: сеть, в которой факты вида DEX (код контрактов, реестр, правило комиссии) сверены, — по справочнику
//! развёртываний первого запуска config/first_run_dex.json (поля `chain_id` и `settings."dex.kind"` записи; тот же
//! встроенный справочник читает экран «Первый запуск», api/first_run_dex.rs). Вместо зашитых номеров сетей в коде
//! пулов (аудит f9c83908, п. 8): сеть площадки (dex.evm_chain_id, Ctx::chain_id) сверяется со списком сетей, где в
//! справочнике есть развёртывание вида.
//! Решение 585 (П1, М3): пометка UNVERIFIED в `source` строки — адрес не из официального источника протокола. Такая
//! строка: (1) сеть вида не сверяет — listed / chains / refusal её не видят; (2) сама DEX не подключается — allowed
//! отказывает по id строки и chainId площадки (families::classify), включить её настройкой нельзя; (3) mentioned её
//! видит: solidly_v1 в такой сети — строгий вариант с обязательными хешами, а не вариант THENA V1. Узел подтвердил
//! адрес — пометку убирают из справочника, код не меняется. Предел: DEX, заведённая вручную под другим id без
//! dex.indexer_id, строке справочника не соответствует — для неё отказа по пометке нет.
//! Кто вызывает: pools/{quickswap_plugin, safeswap_trade, families, bunnyswap, antfarm, antfarm_capacity,
//! antfarm_profile, brokerbot, bundles, degenswap, empire, ammalgam, ammalgam_step, ethervista_reserve}.rs.
//! От чего зависит: ctx_chain.rs (chain_id), config/first_run_dex.json (встроен при сборке).
//! Настройки: dex.evm_chain_id [площадка DEX] (читается через Ctx::chain_id), dex.indexer_id [DEX] (allowed).

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use super::super::ctx::Ctx;
use crate::settings::scope::Scope;

/// Пометка строки справочника с адресом не из официального источника (config/first_run_dex.json, поле source).
pub const UNVERIFIED: &str = "требует проверки узлом";

/// Строка справочника с видом: dex.kind, chain_id, помечена ли UNVERIFIED.
struct Row {
    kind: String,
    chain: u64,
    marked: bool,
}

/// Разобранный справочник: строки с видом и id помеченных DEX (id строки и её dex.indexer_id → chainId).
#[derive(Default)]
struct Rows {
    kinds: Vec<Row>,
    marked: HashMap<String, Vec<u64>>,
}

impl Rows {
    /// Принимает: текст справочника. Повреждённый — пусто (ни одна сеть не сверена: проверка вида не проходит, как при
    /// чужой сети). Ошибок нет.
    fn parse(text: &str) -> Self {
        let all: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let mut out = Self::default();
        for e in all.as_array().into_iter().flatten() {
            let Some(chain) = e["chain_id"].as_u64() else {
                continue;
            };
            let marked = e["source"].as_str().is_some_and(|s| s.contains(UNVERIFIED));
            for id in [&e["id"], &e["settings"]["dex.indexer_id"]] {
                if let (true, Some(id)) = (marked, id.as_str()) {
                    out.marked.entry(id.into()).or_default().push(chain);
                }
            }
            if let Some(kind) = e["settings"]["dex.kind"].as_str() {
                let kind = kind.to_string();
                out.kinds.push(Row {
                    kind,
                    chain,
                    marked,
                });
            }
        }
        out
    }

    /// Есть ли строка вида в сети. Принимает: chainId, виды, считать ли помеченные строки. Ошибок нет.
    fn has(&self, chain: u64, kinds: &[&str], with_marked: bool) -> bool {
        self.kinds.iter().any(|r| {
            r.chain == chain && (with_marked || !r.marked) && kinds.contains(&r.kind.as_str())
        })
    }

    /// Помечена ли DEX индексатора `id` в сети. Ошибок нет.
    fn is_marked(&self, id: &str, chain: u64) -> bool {
        self.marked.get(id).is_some_and(|c| c.contains(&chain))
    }
}

/// Справочник сборки. Ошибок нет.
fn rows() -> &'static Rows {
    static ROWS: OnceLock<Rows> = OnceLock::new();
    ROWS.get_or_init(|| Rows::parse(include_str!("../../../../config/first_run_dex.json")))
}

/// Что делает: допуск DEX к подключению по пометке её строки справочника. Строка — id ключа без «@сеть» (ключ области
/// «DEX» — settings/dex_key.rs) или её dex.indexer_id (ключ с другим именем, settings/indexer_id.rs) + chainId
/// площадки. Принимает: окружение, ключ области «DEX». Ошибки: помечена — «DEX … не подключена: адрес требует проверки
/// узлом …». Сеть спрашивается только у id, помеченного хоть в одной сети.
pub fn allowed(ctx: &Ctx, key: &str) -> Result<(), String> {
    let raw = key.split_once('@').map_or(key, |(id, _)| id);
    let named = ctx
        .settings
        .get_exact("dex.indexer_id", &Scope::Dex(key.into()));
    for id in [Some(raw), named.as_ref().and_then(Value::as_str)] {
        let Some(id) = id.filter(|id| rows().marked.contains_key(*id)) else {
            continue;
        };
        if let Some(chain) = ctx.chain_id().filter(|c| rows().is_marked(id, *c)) {
            return Err(format!(
                "DEX {key} не подключена: адрес {UNVERIFIED} — строка «{id}» (chainId {chain}) справочника «Первый \
                 запуск» помечена, адрес не из официального источника"
            ));
        }
    }
    Ok(())
}

/// Что делает: в сети площадки есть строка любого из видов, в том числе помеченная. Принимает: окружение, виды.
/// Возвращает: да/нет (сеть не задана — нет). Ошибок нет.
pub fn mentioned(ctx: &Ctx, kinds: &[&str]) -> bool {
    ctx.chain_id().is_some_and(|id| rows().has(id, kinds, true))
}

/// Что делает: сети (chainId), где в справочнике есть развёртывание любого из видов без пометки UNVERIFIED.
/// Принимает: виды (значения dex.kind). Возвращает: список без повторов. Ошибок нет.
pub fn chains(kinds: &[&str]) -> Vec<u64> {
    let mut out: Vec<u64> = rows()
        .kinds
        .iter()
        .filter(|r| !r.marked && kinds.contains(&r.kind.as_str()))
        .map(|r| r.chain)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Что делает: сеть площадки (dex.evm_chain_id) — одна из сетей справочника для видов `kinds`. Принимает: окружение,
/// виды. Возвращает: да/нет (сеть не задана — нет). Ошибок нет.
pub fn listed(ctx: &Ctx, kinds: &[&str]) -> bool {
    // Без выделения памяти: путь котировки (ammalgam_step.rs graph_target — fits_ok) спрашивает на каждый шаг.
    ctx.chain_id()
        .is_some_and(|id| rows().has(id, kinds, false))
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

#[cfg(test)]
#[path = "kind_chain_tests.rs"]
mod tests;
