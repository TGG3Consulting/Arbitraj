//! Файл: venues/bsc_dex/pools/v4_native_ur.rs
//! Что делает: решение 584 (G_rec) — «Universal Router этой сети умеет нативный шаг V4»: принят записью З3 (eth_simulateV1
//! четырёх клеток design.md §3 A1 на голове своего узла, tests/data/v4_native_ur_<сеть>_<дата>/), вшитой в сборку, и
//! привязка записи совпала с настройками DEX пула и с кодом роутера в сети:
//! - dex.evm_chain_id площадки = «- chainId: N» README записи;
//! - dex.universal_router = «- universal_router: 0x…», dex.permit2 = «- permit2: 0x…», dex.native_wrapped =
//!   «- native_wrapped: 0x…» (адреса DEX пула);
//! - keccak256 кода по адресу роутера = «- universal_router_keccak: 0x…» (eth_getCode; код по адресу неизменяем —
//!   EIP-6780, поэтому память — по (площадка, адрес роутера), перечитывается раз на поколение настроек: check).
//! Правило записи (judge, чистая функция, по образцу exec/executor/live_rule.rs): в summary.json по каждой клетке
//! (case: pay_first, pay_next, recv_first, recv_next — покупка/продажа нативной, первым и не первым шагом) не меньше одного
//! пула, у которого status 1, got = quoter_out > 0, у роутера после обмена ETH и WETH = 0 (router_eth_after,
//! router_weth_after = «0»), контроль «min = квотер + 1» откатился (min_plus_one_reverted = true); строка со status 0 —
//! необъяснённое, запись не принимается.
//! Записей пока нет (З3 ждёт сервер, release-big/server-prompt-2-draft.md п. 11; ЗИ3 — п. 37): SOURCES пуст — G_rec нет ни
//! в одной сети, нативный пул не пробуется и не торгуется Universal Router (как до решения 584). Новая запись — строка
//! SOURCES и папка tests/data в том же коммите.
//! Кто вызывает: pools/v4_native_gate.rs (rec — синхронно, check — из exec/chain_native.rs перед сборкой команд).
//! От чего зависит: ctx.rs, ctx_chain.rs (chain_id), node/rpc.rs (eth_getCode), pools/registry.rs, serde_json.
//! Настройки: dex.universal_router, dex.permit2, dex.native_wrapped [DEX пула], dex.evm_chain_id [площадка] — только чтение.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use alloy_primitives::{Address, B256, Bytes, keccak256};
use serde_json::{Value, json};

use super::super::ctx::Ctx;
use super::registry::Entry;

/// Принятая запись: сеть и привязка роутера.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accept {
    pub chain: u64,
    pub router: Address,
    pub code: B256,
    pub permit2: Address,
    pub wrapped: Address,
}

/// Вшитые записи З3 (каталог, README.md, summary.json). Пусто до записи с сервера.
const SOURCES: [(&str, &str, &str); 0] = [];

/// Клетки команд design.md §3 A1.
pub const CELLS: [&str; 4] = ["pay_first", "pay_next", "recv_first", "recv_next"];

/// Что делает: правило записи (см. шапку). Принимает: README.md и summary.json. Возвращает: привязку или причину отказа.
/// Ошибок иных нет.
pub fn judge(readme: &str, summary: &str) -> Result<Accept, String> {
    let line = |mark: &str| -> Result<String, String> {
        let found: Vec<&str> = readme
            .lines()
            .filter_map(|l| l.trim_start().strip_prefix(mark))
            .map(|r| r.split_whitespace().next().unwrap_or_default())
            .collect();
        match found.as_slice() {
            [one] => Ok(one.to_string()),
            _ => Err(format!("README: строк «{mark} …» {} — нужна ровно одна", found.len())),
        }
    };
    let addr = |mark: &str| line(mark)?.parse::<Address>().map_err(|e| format!("{mark} {e}"));
    let chain = line("- chainId:")?.parse::<u64>().map_err(|e| format!("chainId: {e}"))?;
    let code = line("- universal_router_keccak:")?.parse::<B256>().map_err(|e| format!("keccak: {e}"))?;
    let rows: Vec<Value> = serde_json::from_str(summary).map_err(|e| format!("summary.json: {e}"))?;
    let zero = |v: &Value| v.as_str() == Some("0");
    for cell in CELLS {
        let proven = rows.iter().filter(|r| r["case"].as_str() == Some(cell)).any(|r| {
            r["status"].as_u64() == Some(1)
                && r["got"].as_str().is_some_and(|g| g != "0" && r["quoter_out"].as_str() == Some(g))
                && zero(&r["router_eth_after"])
                && zero(&r["router_weth_after"])
                && r["min_plus_one_reverted"].as_bool() == Some(true)
        });
        if !proven {
            return Err(format!("клетка {cell}: нет пула, прошедшего по правилу (status 1, got = квотер, роутер пуст, min + 1 — откат)"));
        }
    }
    if let Some(r) = rows.iter().find(|r| r["status"].as_u64() != Some(1)) {
        return Err(format!("необъяснённый откат: {}", r["case"]));
    }
    Ok(Accept {
        chain,
        router: addr("- universal_router:")?,
        code,
        permit2: addr("- permit2:")?,
        wrapped: addr("- native_wrapped:")?,
    })
}

/// Принятые записи (разбор один раз за запуск). Ошибок нет: неразобранная запись — не принята.
pub fn accepted() -> &'static [Accept] {
    static ALL: OnceLock<Vec<Accept>> = OnceLock::new();
    ALL.get_or_init(|| SOURCES.iter().filter_map(|(_, readme, summary)| judge(readme, summary).ok()).collect())
}

/// Память кода роутера: (площадка, адрес роутера) → (поколение настроек чтения, keccak кода).
type Memo = Mutex<HashMap<(String, Address), (u64, B256)>>;

/// Память кода роутера (Memo) процесса. Ошибок нет.
fn memo() -> &'static Memo {
    static M: OnceLock<Memo> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Запись, привязка которой совпала с настройками DEX `id` и сетью площадки (без кода). None — нет. Ошибок нет.
fn bound(ctx: &Ctx, id: &str) -> Option<&'static Accept> {
    let list = accepted();
    if list.is_empty() {
        return None;
    }
    let chain = ctx.chain_id()?;
    let router = ctx.dex_addr("dex.universal_router", id).ok()?;
    let permit2 = ctx.dex_addr("dex.permit2", id).ok()?;
    let wrapped = ctx.dex_addr("dex.native_wrapped", id).ok()?;
    list.iter()
        .find(|a| a.chain == chain && a.router == router && a.permit2 == permit2 && a.wrapped == wrapped)
}

/// Что делает: горячий путь — G_rec по записи и памяти кода (без узла). Принимает: окружение, пул. Ошибок нет.
pub fn rec(ctx: &Ctx, e: &Entry) -> bool {
    rec_id(ctx, e.family.id)
}

/// Что делает: rec по id DEX (pools/v4_native_gate.rs ur_closed — маршрут без записей реестра). Ошибок нет.
pub fn rec_id(ctx: &Ctx, id: &str) -> bool {
    let Some(a) = bound(ctx, id) else {
        return false;
    };
    let g = memo().lock().unwrap_or_else(|p| p.into_inner());
    g.get(&(ctx.place.id.to_string(), a.router)).is_some_and(|(_, code)| *code == a.code)
}

/// Что делает: G_rec со сверкой кода роутера в сети (eth_getCode раз на поколение настроек; память — после полного
/// чтения). Принимает: окружение, пул. Возвращает: да/нет; ошибка чтения узла — нет (сделки нет, следующая попытка
/// читает заново). Ошибок иных нет.
pub async fn check(ctx: &Ctx, e: &Entry) -> bool {
    let Some(a) = bound(ctx, e.family.id) else {
        return false;
    };
    let generation = ctx.settings.generation();
    let key = (ctx.place.id.to_string(), a.router);
    let seen = memo().lock().unwrap_or_else(|p| p.into_inner()).get(&key).copied();
    if let Some((g, code)) = seen
        && g == generation
    {
        return code == a.code;
    }
    let read: Result<Bytes, _> = super::super::node::rpc::call(ctx, "eth_getCode", json!([a.router, "latest"])).await;
    let Ok(code) = read else {
        return seen.is_some_and(|(_, c)| c == a.code);
    };
    let hash = keccak256(&code);
    memo().lock().unwrap_or_else(|p| p.into_inner()).insert(key, (generation, hash));
    hash == a.code
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Записей З3 в сборке пока нет — G_rec не принят ни в одной сети (нативный пул Universal Router не торгуется).
    /// Правило на записи — тест ждёт З3 (tests/data/v4_native_ur_ethereum_<дата>/).
    #[test]
    fn no_record_no_router() {
        assert!(accepted().is_empty());
        assert!(judge("", "[]").is_err());
    }
}
