//! Запись исходного хеша и nonce RFQ до первого сетевого вызова. Только открытые поля остаются в журнале; req — для sending.rs.
#[path="gate.rs"]
mod gate;
pub(super) use gate::Gate;
use super::super::{ctx::Ctx, exec, ext_source, parts::Parts, send, wallet};
use super::routing;
use crate::{
    core::types::{SendMethod, TradeRequest, TxOutcome},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        pending::PendingRef,
        settlement_intent as intent,
    },
};
use alloy_primitives::{B256, U256};
pub(super) struct Dispatch {
    pub(super) key: String,
    pub(super) expiry: u64,
    pub(super) gate: Gate,
    pub(super) parse: exec::swap_ctx::SwapCtx,
    pub(super) req: TradeRequest,
}

impl Dispatch {
    fn cap(&self, ctx: &Ctx) -> GatewayResult<U256> {
        super::super::num::to_units(ctx.dec(self.gate.budget())?, 18)
            .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "Некорректный лимит газа RFQ"))
    }
    fn active(&self, ctx: &Ctx) -> bool {
        self.gate.active(ctx, self.expiry)
    }
}
tokio::task_local! {pub(super) static DISPATCH: Dispatch;}

/// Сверяет срок перед сохранением хеша; в журнал — только публичные поля. `ready` = None — отправка строителям (решение 670).
pub(in crate::venues::bsc_dex) fn marker_as(
    ctx: &Ctx,
    hash: B256,
    nonce: u64,
    ready: Option<&[send::ready::Ready]>,
    need: U256,
    fee_only: U256,
) -> GatewayResult<Option<PendingRef>> {
    DISPATCH
        .try_with(|d| {
            if matches!(d.gate, Gate::Native { mixed: true, .. } | Gate::Raindex { mixed: true, .. } | Gate::Epsilon { mixed: true, .. }) && (
                intent::current_key().as_deref() != Some(d.key.as_str()) ||
                ready.is_some_and(|all| all.is_empty() || all.iter().any(|r| r.method != SendMethod::Single))
            ) {
                return Err(ctx.err(ErrorCode::NoRoute,"Ключ денежного шага или состав каналов источника изменились"));
            }
            let capped=if matches!(d.gate,Gate::Tokenlon(_)){fee_only}else{need};
            let ready = ready.unwrap_or_default();
            if capped > d.cap(ctx)? || !d.active(ctx) || send::tip(ready).is_some() {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    "Допуск, срок RFQ или состав каналов изменился до отправки",
                ));
            }
            let bundle = ready.iter().all(|r| r.method == SendMethod::Bundle);
            let how = if bundle { SendMethod::Bundle } else { SendMethod::Single };
            let pending = send::track::Tracked::bare(TxOutcome::Pending, None);
            let chain = exec::chain_tx::chain_tx(
                hash,
                nonce,
                ready.iter().map(|r| r.ch.id.to_string()).collect(),
                how,
                &pending,
                None,
            );
            let mut parse = d.parse.clone();
            parse.chain = Some(chain);
            Ok(Some(PendingRef {
                nonce: Some(nonce),
                venue_ref: Some(hash.to_string()),
                parse: Some(serde_json::to_value(parse).map_err(|_| {
                    ctx.err(ErrorCode::Internal, "Не удалось сохранить контекст RFQ")
                })?),
                ..Default::default()
            }))
        })
        .unwrap_or(Ok(None))
}

/// До вызова любого канала сохраняет остановку очереди. При отмене future во время сетевого запроса nonce остаётся зарезервированным.
pub(in crate::venues::bsc_dex) async fn reserve(
    ctx: &Ctx,
    slot: &wallet::nonce::Slot,
    marker: &PendingRef,
) -> GatewayResult<()> {
    let Some(parse) =
        exec::swap_ctx::SwapCtx::of(marker).filter(|c| ext_source::proof::count(c) > 0)
    else {
        return Ok(());
    };
    let chain = parse
        .chain
        .ok_or_else(|| ctx.err(ErrorCode::Internal, "Нет номера транзакции RFQ"))?;
    let w = ctx.wallet()?;
    let hold = slot.hold();
    let state = hold.halt(
        "Ожидается подтверждение отправки RFQ".into(),
        chain.nonce,
        chain.hash,
    );
    let body = serde_json::to_string(&state).map_err(|_| {
        ctx.err(
            ErrorCode::Internal,
            "Не сформирована запись очереди кошелька",
        )
    })?;
    // Решение 497 (W1, место №7): резервирование уже в памяти Nonces, запись — без ожидания коммита.
    let db = ctx.journal.db();
    let done = wallet::persist::done(ctx, &w.queue_key);
    crate::storage::wallet_queue::save(db, &w.queue_key, body, done);
    let (valid, k) = DISPATCH.with(|d| (d.active(ctx), d.key.clone()));
    if valid {
        return Ok(());
    }
    let error = |_| {
        ctx.err(
            ErrorCode::OutcomeUnknown,
            "Передачи в сеть не было, запись очереди требует сверки",
        )
        .pending(marker.clone())
    };
    let entry = intent::load(db, &k)
        .await
        .map_err(error)?
        .ok_or_else(|| error(String::new()))?;
    intent::archive_attempt(db, &k, &entry, "RFQ закрыта до первой сетевой отправки")
        .await
        .map_err(error)?;
    let free = hold.free();
    wallet::queue_store::save(ctx, &free).await;
    Err(ctx.err(
        ErrorCode::NoRoute,
        "Срок или допуск RFQ изменился во время резервирования до отправки",
    ))
}

pub(super) async fn submit<F>(
    p: &Parts,
    req: &TradeRequest,
    dispatch: Dispatch,
    send: F,
) -> GatewayResult<exec::txs::Done>
where
    F: std::future::Future<Output = GatewayResult<exec::txs::Done>>,
{
    let ctx = &p.ctx;
    let db = ctx.journal.db();
    let k = dispatch.key.clone();
    let parse = dispatch.parse.clone();
    let mixed = matches!(dispatch.gate, Gate::Native { mixed: true, .. } | Gate::Raindex { mixed: true, .. } | Gate::Epsilon { mixed: true, .. });
    let sent = if mixed {
        if intent::current_key().as_deref() != Some(k.as_str()) || (parse.raindex.is_none() && parse.epsilon.is_none() && parse.native_rfq.is_none()) {
            return Err(routing::no(p,"Нет исходного ключа денежного свопа"));
        }
        DISPATCH.scope(dispatch, send).await
    } else {
        intent::scope(db, &k, intent::Request::Order(Box::new(req.clone())), DISPATCH.scope(dispatch, send)).await
    };
    match sent {
        Ok(d) => Ok(d),
        Err(e) if e.tx.is_some() => Err(parse.attach(e)),
        Err(e) => {
            if let Some(entry) = intent::load(db, &k).await.map_err(|_| {
                ctx.err(
                    ErrorCode::OutcomeUnknown,
                    "Проверка журнала отправки RFQ недоступна",
                )
            })? {
                return Err(ctx
                    .err(
                        ErrorCode::OutcomeUnknown,
                        "RFQ зарегистрирован перед отправкой; нужен исход по хешу",
                    )
                    .pending(entry.lookup));
            }
            Err(e)
        }
    }
}
pub(in crate::venues::bsc_dex) async fn native_send<F>(
    p: &Parts,
    req: &TradeRequest,
    expiry: u64,
    generation: u64,
    parse: &exec::swap_ctx::SwapCtx,
    send: F,
) -> GatewayResult<exec::txs::Done>
where
    F: std::future::Future<Output = GatewayResult<exec::txs::Done>>,
{
    let mixed = req.route.as_ref().is_some_and(|r|matches!(r.mode,crate::core::types::RouteMode::NativeRfqSettlement(Some(_))) || super::super::raindex::routing::mixed_ticket(r).is_some() || super::super::epsilon::routing::mixed_ticket(r).is_some());
    let dispatch = Dispatch {
        key: if mixed {
            intent::current_key().ok_or_else(|| routing::no(p,"Денежный своп требует действующего ключа"))?
        } else {
            super::execute::key(p, req)?
        },
        expiry,
        gate: Gate::of(parse, generation, mixed),
        parse: parse.clone(),
        req: req.clone(),
    };
    submit(p, req, dispatch, send).await
}
