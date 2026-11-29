//! Файл: venues/bsc_dex/exec/presell_warm/inline.rs
//! Что делает: проверка поля баланса (О-65, решение 407) на блоке сделки прямо в предпроверке, когда фоновая задача
//! ещё не дала записи для этого блока. Живой бот 29.11.2026 (сборка cb03daa5e), CREO mexc → bsc_dex, сделки
//! 20261129173546231CREO и 20261129173550…CREO: план продажи 268 869.8 и 151 331.85 CREO урезан решением 380 до
//! «проверено не больше 46 842.19 монет» — это сумма CREO во всех пулах V2/V3 вне маршрута (exec/dry_fund.rs plan),
//! то есть путь пополнения источниками, по которому симуляция идёт, только когда подмены баланса нет. Фоновая задача
//! (presell_warm/worker.rs) стартует вместе с предпроверкой (core/precheck.rs steps), работает классом фона и
//! публикует запись строго для одного блока; запись для блока котировки к шагу «проверка продажи» могла не появиться,
//! и решение 407 («проверяется продажа ПОЛНОГО объёма») не применялось из-за времени, а не из-за токена.
//! Теперь записи для блока нет — та же функция проверки (worker::prepare → presell_layout::verify, со снимком отказа)
//! выполняется на этом же блоке (заголовок по номеру, хеш — в симуляцию с requireCanonical) классом вызывающего.
//! Защита та же: тот же код проверки, тот же кошелёк, тот же канонический блок; отказ проверки — штатное пополнение
//! источниками, как раньше. Номер сети узла проверяется так же, как у фоновой задачи (eth_chainId), параллельно.
//! Кто вызывает: exec/presell_credit/prepare.rs.
//! От чего зависит: presell_warm.rs (Cache, Record, Stamp), presell_warm/worker.rs (prepare), node/rpc.rs,
//! quote/white_state.rs (head).
//! Настройки: нет своих (presell.balance_slot_scan — включение пути, проверяет вызывающий).

use super::super::presell_layout as layout;
use super::{Cache, JobKey, Record, Stamp};
use crate::core::types::NoCredit;
use crate::venues::bsc_dex::{
    ctx::Ctx,
    node::{call::block_tag, rpc},
    quote::white_state,
};
use alloy_primitives::{Address, U64, U256};

impl Cache {
    /// Есть ли запись (готовое поле или отказ проверки) ровно для блока n. Принимает: кошелёк, токен, блок, поколение
    /// настроек. Возвращает: true — запись этого блока есть (её итог окончателен для блока). Ошибок нет.
    pub(in crate::venues::bsc_dex::exec) fn settled(
        &self,
        wallet: Address,
        t: Address,
        n: u64,
        generation: u64,
    ) -> bool {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let key = (wallet, t, generation);
        s.jobs
            .get(&key)
            .and_then(|j| j.record.as_ref())
            .or_else(|| s.recent.iter().find(|(k, _)| *k == key).map(|(_, r)| r))
            .is_some_and(|r| r.stamp.number == n)
    }

    /// Запись проверки на месте — в задачу (если интерес держится), только если у задачи нет записи новее или того же
    /// блока: поздний результат старого блока не заменяет свежий. Принимает: ключ, блок, хеш, итог, снимок отказа.
    /// Возвращает: метку записи (job = 0 — задачи нет). Ошибок нет.
    pub(super) fn adopt(
        &self,
        key: JobKey,
        h: white_state::Head,
        funds: super::Funds,
        negative: Option<layout::Negative>,
    ) -> Stamp {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.inline = s.inline.saturating_add(1);
        let mut stamp = Stamp {
            job: 0,
            generation: key.2,
            number: h.number.to::<u64>(),
            hash: h.hash,
        };
        if let Some(j) = s.jobs.get_mut(&key) {
            stamp.job = j.id;
            if j.record
                .as_ref()
                .is_none_or(|r| r.stamp.number < stamp.number)
            {
                j.last_error = None;
                j.record = Some(Record {
                    stamp,
                    funds,
                    retry_used: false,
                    negative,
                });
            }
        }
        stamp
    }
}

/// Проверка поля баланса на блоке n сейчас (см. шапку). Принимает: окружение, кошелёк, токен, номер блока котировки.
/// Возвращает: (метка с хешем блока, поле, баланс кошелька на блоке). Ошибки: (NoCredit::Node, текст) — другая сеть
/// узла, заголовок блока не прочитан или другой высоты; (NoCredit::Unproven, причина presell_layout) — отказ поля.
pub(in crate::venues::bsc_dex::exec) async fn prove(
    ctx: &Ctx,
    wallet: Address,
    t: Address,
    n: u64,
) -> Result<(Stamp, layout::BalanceField, U256), (NoCredit, String)> {
    let cache = ctx.evm_chain.presell();
    let key = (wallet, t, ctx.settings.generation());
    let tag = block_tag(n);
    let (chain, head) = tokio::join!(
        rpc::call::<U64>(ctx, "eth_chainId", serde_json::json!([])),
        white_state::head(ctx, &tag)
    );
    let node = |why: String| (NoCredit::Node, why);
    match chain {
        Ok(x) if Some(x.to::<u64>()) == ctx.chain_id() => {}
        Ok(_) => return Err(node("узел сообщил другую сеть".into())),
        Err(e) => return Err(node(format!("проверка сети: {}", e.message))),
    }
    let h = head.map_err(|e| node(format!("заголовок блока {n}: {}", e.message)))?;
    if h.number.to::<u64>() != n {
        return Err(node(format!("узел вернул другую высоту вместо {n}")));
    }
    let (funds, negative) = super::worker::prepare(ctx, key, h, cache).await;
    let stamp = cache.adopt(key, h, funds.clone(), negative);
    funds
        .map(|(_, field, balance)| (stamp, field, balance))
        .map_err(|why| (NoCredit::Unproven, why))
}
