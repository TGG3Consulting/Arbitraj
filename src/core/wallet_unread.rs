//! Файл: core/wallet_unread.rs
//! Что делает: решение 618 (К17; 562-к) — квитанция перевода НА КОШЕЛЁК DEX с нашим хешем пришла, но не разобрана: это
//! сбой чтения узла, а не беда монеты — так же повиснет любой следующий перевод на этот кошелёк. Поэтому — пауза КОШЕЛЬКА
//! (Risk.wallet_paused, wallet_pause.rs), как пауза площадки у биржи (transfer_unread_stop.rs), а монета остаётся в
//! торговле на других кошельках и биржах. Одна попытка на перевод; снимается сама, когда зачислены все переводы, её
//! поставившие, или человеком («Снять паузу»); сверка балансов её не снимает (reconcile_wallet.rs maybe_lift).
//! Учёт переводов — тот же, что у площадок (deposit_unread_open.rs), под ключом кошелька (slot). Кошелёк уже на паузе по
//! другой причине — та остаётся, наша не ставится и не снимается.
//! Кто вызывает: core/transfer_unread.rs (apply — pause), deposit_unread_open.rs (on_credited), wallet_pause.rs (forget).
//! От чего зависит: wallet_pause.rs, deposit_unread_open.rs, dex_account.rs (кошелёк сделки), risk.rs, notify, deps.rs.
//! Настройки: нет.

use serde_json::json;

use crate::core::types::{DexAccountId, VenueId};
use crate::gateway::errors::GatewayError;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::deposit_unread_open::{self as open, Lift};
use super::engine::{Core, lk};
use super::risk::Risk;
use super::transfer_credit::Leg;
use super::wallet_pause::{WalletPause, key};

/// Начало причины паузы — по нему видно, чья она.
pub const WHY: &str = "квитанция зачисления не разобрана";

/// Ключ учёта переводов кошелька среди площадок (имя с пробелом площадкой быть не может).
fn slot(id: &str) -> VenueId {
    VenueId(format!("кошелёк {id}"))
}

/// Кошелёк сделки перевода. None — перевод не сделки (возврат денег): кошелёк по нему не узнать. Ошибок нет.
fn wallet(core: &Core, leg: &Leg<'_>) -> Option<DexAccountId> {
    let deal = lk(&core.inner.deals).get(leg.deal).cloned()?;
    super::dex_account::of(core, &deal).ok().flatten()
}

/// Что делает: пауза кошелька-получателя и учёт перевода (одним захватом замка), журнал core.transfer_unread и risk.stop с
/// «Снять паузу» — только если пауза новая. Принимает: ядро, перевод, ошибку. Возвращает: false — кошелёк не известен
/// (вызывающий ставит карантин монеты, как раньше). Ошибок нет.
pub(super) async fn pause(core: &Core, leg: &Leg<'_>, e: &GatewayError) -> bool {
    let Some(w) = wallet(core, leg) else {
        return false;
    };
    let deps = &core.inner.deps;
    let id = key(core, leg.to, &w.0);
    let name = deps.settings.accounts().wallet(&w.0);
    let p = WalletPause {
        name: name.map_or_else(|| w.0.clone(), |x| x.name),
        venue: leg.to.0.clone(),
        why: format!("{WHY}: {} {} — {}", leg.deal, leg.asset.ticker, e.message),
        wallet: w.0.clone(),
    };
    let fresh = {
        let mut r = lk(&core.inner.risk);
        open::register(&mut r, &slot(&id), &leg.tx, leg.deal);
        let fresh = !r.wallet_paused.contains_key(&id);
        if fresh {
            r.wallet_paused.insert(id.clone(), p.clone());
        }
        fresh
    };
    super::risk::publish(core);
    let text = format!(
        "{}: перевод {} на {} ({}) — {WHY}: {}",
        leg.deal,
        leg.asset.ticker,
        leg.to.0,
        p.who(),
        e.message
    );
    let data = json!({"deal": leg.deal, "tx": leg.tx, "sign": "hash", "action": "wallet_pause", "fresh": fresh});
    let v = Some(leg.to.0.as_str());
    deps.log(Level::Warn, "core.transfer_unread", v, &text, Some(data))
        .await;
    if fresh {
        let tg = h::Msg::new(h::STOP, format!("Пауза: {}", p.who()))
            .line(format!("{} → {}", leg.asset.ticker, h::venue(&leg.to.0)))
            .kv("Транзакция", &leg.tx)
            .reason(&e.message)
            .line(
                "Новые сделки этим кошельком не начинаются, идущие продолжаются, монета торгуется на других. Пауза \
                 снимется сама, когда зачислятся все переводы, которые её поставили; или «Снять паузу»",
            )
            .todo("проверить узел сети: квитанция транзакции есть, но прочитать её не удалось")
            .id(leg.deal)
            .render();
        let acts = vec![crate::notify::acts::resume_wallet(&id, &p.name)];
        deps.notify_acts("risk.stop", v, &tg, acts).await;
    }
    true
}

/// Человек снял паузу кошелька — учёт переводов снят. Принимает: состояние риска, ключ паузы. Ошибок нет.
pub fn forget(r: &mut Risk, id: &str) {
    open::forget(r, &slot(id));
}

/// Что делает: перевод зачислен — последний из поставивших паузу снимает её (только нашу). Принимает: ядро, перевод.
/// Ошибок нет.
pub(super) async fn on_credited(core: &Core, leg: &Leg<'_>) {
    let Some(w) = wallet(core, leg) else { return };
    let id = key(core, leg.to, &w.0);
    let lifted = {
        let mut r = lk(&core.inner.risk);
        let Lift::Other { deals, .. } = open::credited(&mut r, &slot(&id), &leg.tx) else {
            return;
        };
        let ours = r
            .wallet_paused
            .get(&id)
            .is_some_and(|p| p.why.starts_with(WHY));
        ours.then(|| r.wallet_paused.remove(&id))
            .flatten()
            .zip(Some(deals))
    };
    let Some((p, deals)) = lifted else { return };
    super::risk::publish(core);
    let deals = deals.join(", ");
    let text = format!(
        "Пауза снята автоматически: {} ({id}) — перевод сделки {} зачислен; паузу «{WHY}» ставили переводы сделок \
         {deals} — все зачислены (решение 618)",
        p.who(),
        leg.deal
    );
    let deps = &core.inner.deps;
    let v = Some(leg.to.0.as_str());
    deps.log(Level::Info, "core.control", v, &text, None).await;
    let tg = h::Msg::new(h::OK, format!("{} снова торгует", p.who()))
        .kv("Была пауза", WHY)
        .line(format!(
            "Переводы сделок {deals} зачислены — бот снял паузу сам"
        ))
        .id(leg.deal)
        .render();
    deps.notify("risk.auto_resumed", v, &tg).await;
}
