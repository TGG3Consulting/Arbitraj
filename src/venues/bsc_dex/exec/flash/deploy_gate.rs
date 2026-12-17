//! Файл: venues/bsc_dex/exec/flash/deploy_gate.rs
//! Что делает: решение 566 (проект 14.3; review-1 небл.: «flash_sim для Aave/Morpho обязателен до первой отправки») —
//! запрет развёртывания заёмщика FlashCycle в сети, пока запись живой симуляции flash_v1_<сеть>_live_<дата>
//! (tests/data/…/summary.json, коллектор tools/flash_record/flash_sim.py: eth_simulateV1 вызова flash с подменой кода
//! заёмщика и исполнителя на живом блоке, по каждому кредитору настройки) для ЭТОГО кода заёмщика (SHA-256
//! FlashCycle.bin-runtime) и этой сети (chainId) не приняла ни одного кредитора: принят = симуляция без отката, событие
//! CycleDone заёмщика, у кошелька прирост базы ≥ minProfit (И1, И3, И7). Правило шага исполнителя — его собственная
//! приёмка (exec/executor/deploy_gate.rs), здесь не повторяется. Обходной настройки нет: запрет снимает только запись.
//! Записи вшиваются в сборку (RECORDS: include_str! файла записи); пока записей с сервера нет — список пуст и
//! развёртывание закрыто во всех сетях с причиной «нужна запись».
//! Кто вызывает: exec/flash/deploy.rs (quote — warning, deploy — отказ первым), venue_flash.rs, тесты.
//! От чего зависит: exec/flash/code.rs (runtime_sha256), exec/executor/live_proof.rs (chain_of), serde_json.
//! Настройки: нет (факт о собранном коде, не настройка торговли).

use serde::Deserialize;

use super::super::super::ctx::Ctx;
use super::super::executor::live_proof;
use super::code;

/// Записи живой симуляции заёмщика (summary.json коллектора), вшитые в сборку. Пусто — записей с сервера ещё нет.
const RECORDS: &[&str] = &[];

/// Сводка записи (summary.json коллектора tools/flash_record/flash_sim.py).
#[derive(Debug, Deserialize)]
pub struct Summary {
    pub chain_id: u64,
    pub flash_runtime_sha256: String,
    pub block: u64,
    pub cases: Vec<Case>,
}

/// Один кредитор в записи.
#[derive(Debug, Deserialize)]
pub struct Case {
    /// «вид адрес», как в dex_dex.lenders.
    pub lender: String,
    /// Симуляция без отката.
    pub ok: bool,
    /// Событие CycleDone заёмщика есть.
    pub cycle_done: bool,
    /// Прирост базы у кошелька ≥ minProfit (И7).
    pub profit_ok: bool,
    /// Причина отката (если был).
    #[serde(default)]
    pub why: Option<String>,
}

impl Case {
    /// Что делает: кредитор принят записью (см. шапку). Ошибок нет.
    pub fn accepted(&self) -> bool {
        self.ok && self.cycle_done && self.profit_ok
    }
}

/// Что делает: причина запрета для данных записей (проверяемо тестом). Принимает: записи (текст JSON), сеть, SHA-256
/// кода заёмщика. Возвращает: None — разрешено; Some — причина. Ошибок нет (запись не разбирается — её нет).
pub fn refusal_for(records: &[&str], chain: Option<u64>, sha: Option<&str>) -> Option<String> {
    let (Some(chain), Some(sha)) = (chain, sha) else {
        return Some("развёртывание заёмщика запрещено: не известны сеть (dex.evm_chain_id) или хеш кода заёмщика".into());
    };
    let mine: Vec<Summary> = records
        .iter()
        .filter_map(|t| serde_json::from_str::<Summary>(t).ok())
        .filter(|s| s.chain_id == chain && s.flash_runtime_sha256 == sha)
        .collect();
    if mine.iter().any(|s| s.cases.iter().any(Case::accepted)) {
        return None;
    }
    let tried: Vec<String> = mine
        .iter()
        .flat_map(|s| s.cases.iter().map(move |c| format!("{} (блок {}): {}", c.lender, s.block, c.why.as_deref().unwrap_or("не принят"))))
        .collect();
    Some(format!(
        "развёртывание заёмщика FlashCycle запрещено: запись живой симуляции flash_v1 сети {chain} для кода {} не приняла ни \
         одного кредитора{} — нужна запись с сервера (tools/flash_record/flash_sim.py, все виды кредиторов, включая Aave и \
         Morpho). Обходной настройки нет",
        &sha[..sha.len().min(12)],
        if tried.is_empty() { " (записи нет)".to_string() } else { format!(": {}", tried.join("; ")) }
    ))
}

/// Что делает: причина запрета для сети окружения. None — разрешено. Ошибок нет.
pub fn for_ctx(ctx: &Ctx) -> Option<String> {
    refusal_for(RECORDS, live_proof::chain_of(ctx), code::runtime_sha256())
}

/// Что делает: принят ли кредитор записью сети окружения (проба S6 перед первой отправкой займа у этого кредитора —
/// обязательна, review-1). Принимает: окружение, подпись кредитора «вид адрес». Ошибок нет.
pub fn lender_proven(ctx: &Ctx, lender: &str) -> bool {
    let (Some(chain), Some(sha)) = (live_proof::chain_of(ctx), code::runtime_sha256()) else { return false };
    RECORDS
        .iter()
        .filter_map(|t| serde_json::from_str::<Summary>(t).ok())
        .filter(|s| s.chain_id == chain && s.flash_runtime_sha256 == sha)
        .any(|s| s.cases.iter().any(|c| c.accepted() && c.lender.eq_ignore_ascii_case(lender)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 14.3: без записи — запрет; запись другой сети или другого кода — запрет; принят хотя бы один кредитор — пропуск.
    #[test]
    fn gate_by_record() {
        let sha = "ab".repeat(32);
        assert!(refusal_for(&[], Some(56), Some(&sha)).is_some_and(|w| w.contains("записи нет")));
        let rec = |chain: u64, ok: bool| {
            format!(
                r#"{{"chain_id":{chain},"flash_runtime_sha256":"{sha}","block":1,"cases":[{{"lender":"aave_v3 0x01","ok":{ok},"cycle_done":{ok},"profit_ok":{ok},"why":"откат"}}]}}"#
            )
        };
        let (good, bad, other) = (rec(56, true), rec(56, false), rec(1, true));
        assert!(refusal_for(&[&good], Some(56), Some(&sha)).is_none());
        assert!(refusal_for(&[&bad], Some(56), Some(&sha)).is_some_and(|w| w.contains("откат")));
        assert!(refusal_for(&[&other], Some(56), Some(&sha)).is_some());
        assert!(refusal_for(&[&good], Some(56), Some(&"cd".repeat(32))).is_some());
        assert!(refusal_for(&[&good], None, Some(&sha)).is_some());
        // Вшитых записей пока нет — во всех сетях закрыто.
        assert!(refusal_for(RECORDS, Some(56), code::runtime_sha256()).is_some());
    }
}
