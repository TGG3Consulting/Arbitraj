//! Файл: venues/bsc_dex/pools/v4_native_ur.rs
//! Что делает: решение 584 (G_rec) — «Universal Router этой сети умеет нативный шаг V4»: принят записью З3 (eth_simulateV1
//! четырёх клеток design.md §3 A1 на голове своего узла, tests/data/v4_native_ur_<сеть>_<дата>/), вшитой в сборку, и
//! привязка записи совпала с настройками DEX пула и с кодом роутера в сети:
//! - dex.evm_chain_id площадки = «- chainId: N» README записи;
//! - dex.universal_router = «- universal_router: 0x…», dex.permit2 = «- permit2: 0x…», dex.native_wrapped =
//!   «- native_wrapped: 0x…» (роутер и Permit2 — DEX пула, обёртка — площадки);
//! - keccak256 кода по адресу роутера = «- universal_router_keccak: 0x…» (eth_getCode; код по адресу неизменяем —
//!   EIP-6780, поэтому совпавший годен до конца процесса; читает только фон — warm, exec/native_warm.rs; Д4).
//! Правило записи (judge, чистая функция, по образцу exec/executor/live_rule.rs): вид пула (family: v4, infinity_cl,
//! infinity_bin) принят, если по каждой его клетке (case: pay_first, pay_next, recv_first, recv_next — покупка/продажа
//! нативной, первым и не первым шагом) есть пул, у которого status 1, got = quoter_out > 0 = кредит события Swap, у роутера
//! после обмена ETH и WETH = 0 (router_eth_after, router_weth_after = «0»), контроль «минимум + 1» откатился
//! (min_plus_one_reverted = true). Строка со status 0 — необъяснённое, запись не принимается целиком; принятых видов нет — не
//! принята. Вид без своих клеток закрыт, даже если роутер тот же (Infinity CL и Bin — один роутер).
//! Записи 23.12.2026 (scripts/record_native_ur_cells.py, публичные узлы, один закреплённый блок на запись): З3 — Ethereum,
//! ЗИ3 — BSC, Universal Router Uniswap 2.0 и PancakeSwap Infinity; Arbitrum One — Uniswap 2.0; Base —
//! Uniswap 2.1.2. Решение 617: Base, PancakeSwap Infinity (24.12.2026) — только CL (Bin закрыт). Новая запись — строка SOURCES и папка tests/data в том же коммите. Кодирование клеток записи = кодирование бота — tests/v4native_584_ur_record.rs.
//! Кто вызывает: pools/v4_native_gate.rs, exec/chain_native.rs (rec — память, без узла), exec/native_warm.rs (warm).
//! От чего зависит: ctx.rs, ctx_chain.rs (chain_id), node/rpc.rs (eth_getCode), pools/registry.rs, serde_json.
//! Настройки: dex.kind, dex.universal_router, dex.permit2 [DEX пула], dex.native_wrapped, dex.evm_chain_id [площадка] — только чтение.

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
    /// Виды пулов, чьи клетки приняты (имена family записи; вид DEX → имя — family).
    pub families: Vec<&'static str>,
}

/// Вшитая запись: (каталог, README.md, summary.json).
macro_rules! rec {
    ($d:literal) => {
        ($d, include_str!(concat!("../../../../", $d, "/README.md")), include_str!(concat!("../../../../", $d, "/summary.json")))
    };
}

/// Вшитые записи З3 (Ethereum), ЗИ3 (BSC, два роутера), Arbitrum One и Base (два роутера).
pub const SOURCES: [(&str, &str, &str); 6] = [
    rec!("tests/data/v4_native_ur_ethereum_2026-12-23"),
    rec!("tests/data/v4_native_ur_bsc_uniswap_2026-12-23"),
    rec!("tests/data/v4_native_ur_bsc_infinity_2026-12-23"),
    rec!("tests/data/v4_native_ur_arbitrum_2026-12-23"),
    rec!("tests/data/v4_native_ur_base_2026-12-23"),
    rec!("tests/data/v4_native_ur_base_infinity_2026-12-24"),
];

/// Вид DEX (dex.kind) → имя вида пула в записи.
const FAMILIES: [(&str, &str); 3] = [
    ("uniswap_v4", "v4"),
    ("pancakeswap_infinity_cl", "infinity_cl"),
    ("pancakeswap_infinity_bin", "infinity_bin"),
];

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
    let good = |r: &Value| {
        r["status"].as_u64() == Some(1)
            && r["got"].as_str().is_some_and(|g| g != "0" && r["quoter_out"].as_str() == Some(g))
            && r["got_eq_swap_credit"].as_bool() == Some(true)
            && zero(&r["router_eth_after"])
            && zero(&r["router_weth_after"])
            && r["min_plus_one_reverted"].as_bool() == Some(true)
    };
    let proven = |family: &str, cell: &str| {
        rows.iter().any(|r| r["family"].as_str() == Some(family) && r["case"].as_str() == Some(cell) && good(r))
    };
    let families: Vec<&'static str> =
        FAMILIES.iter().map(|(_, f)| *f).filter(|f| CELLS.iter().all(|c| proven(f, c))).collect();
    if families.is_empty() {
        return Err("нет вида пула, у которого прошли все четыре клетки (status 1, got = квотер = кредит Swap, роутер пуст, \
                    минимум + 1 — откат)"
            .into());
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
        families,
    })
}

/// Принятые записи (разбор один раз за запуск). Ошибок нет: неразобранная запись — не принята.
pub fn accepted() -> &'static [Accept] {
    static ALL: OnceLock<Vec<Accept>> = OnceLock::new();
    ALL.get_or_init(|| SOURCES.iter().filter_map(|(_, readme, summary)| judge(readme, summary).ok()).collect())
}

/// Память кода роутера: (chainId, адрес роутера) → keccak прочитанного кода. Код по адресу неизменяем: совпавший с записью
/// годен до конца процесса; другой адрес — другой ключ.
type Memo = Mutex<HashMap<(u64, Address), B256>>;

/// Память кода роутера (Memo) процесса. Ошибок нет.
fn memo() -> &'static Memo {
    static M: OnceLock<Memo> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Код роутера записи прочитан и совпал. Ошибок нет.
fn matched(a: &Accept) -> bool {
    memo().lock().unwrap_or_else(|p| p.into_inner()).get(&(a.chain, a.router)) == Some(&a.code)
}

/// Запись, привязка которой совпала с настройками DEX `id` и сетью площадки (без кода). None — нет. Ошибок нет.
fn bound(ctx: &Ctx, id: &str) -> Option<&'static Accept> {
    let list = accepted();
    if list.is_empty() {
        return None;
    }
    let chain = ctx.chain_id()?;
    let kind = ctx.dex_text("dex.kind", id).ok()?;
    let family = FAMILIES.iter().find(|(k, _)| *k == kind.trim())?.1;
    let router = ctx.dex_addr("dex.universal_router", id).ok()?;
    let permit2 = ctx.dex_addr("dex.permit2", id).ok()?;
    let wrapped = ctx.addr("dex.native_wrapped").ok()?; // настройка площадки, не DEX
    list.iter().find(|a| {
        a.chain == chain && a.router == router && a.permit2 == permit2 && a.wrapped == wrapped && a.families.contains(&family)
    })
}

/// Что делает: горячий путь — G_rec по записи и памяти кода (без узла). Принимает: окружение, пул. Ошибок нет.
pub fn rec(ctx: &Ctx, e: &Entry) -> bool {
    rec_id(ctx, e.family.id)
}

/// Что делает: rec по id DEX (pools/v4_native_gate.rs ur_closed — маршрут без записей реестра). Ошибок нет.
pub fn rec_id(ctx: &Ctx, id: &str) -> bool {
    bound(ctx, id).is_some_and(matched)
}

/// Что делает: запись к DEX `id` привязана, но код её роутера ещё не прочитан (или не тот) — для причины ворот. Ошибок нет.
pub fn unread(ctx: &Ctx, id: &str) -> bool {
    bound(ctx, id).is_some_and(|a| !matched(a))
}

/// Что делает: фоновая сверка кода роутера DEX `id` (exec/native_warm.rs: старт и изменения настроек) — единственное место,
/// где код читается: сборка команд и сделка узел не ждут. Нет привязки или код уже совпал — без запроса; не совпавший
/// читается заново. Возвращает: нужен ли повтор (узел не ответил). Ошибок нет.
pub async fn warm(ctx: &Ctx, id: &str) -> bool {
    let Some(a) = bound(ctx, id).filter(|a| !matched(a)) else {
        return false;
    };
    let read: Result<Bytes, _> = super::super::node::rpc::call(ctx, "eth_getCode", json!([a.router, "latest"])).await;
    let Ok(code) = read else {
        return true;
    };
    memo().lock().unwrap_or_else(|p| p.into_inner()).insert((a.chain, a.router), keccak256(&code));
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Все вшитые записи приняты правилом; пустая — нет. Подробно — tests/v4native_584_ur_record.rs.
    #[test]
    fn sources_accepted() {
        assert_eq!(accepted().len(), SOURCES.len());
        assert!(judge("", "[]").is_err());
    }
}
