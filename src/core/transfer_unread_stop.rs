//! Файл: core/transfer_unread_stop.rs
//! Что делает: решение 562 (Р14) — исполнение решений transfer_unread.rs: (а) у биржи-получателя — пауза площадки
//! auto_pause::Kind::DepositUnread и перевод в учёт deposit_unread_open.rs (одним захватом замка риска; снимется сама,
//! когда зачислятся все переводы, её поставившие, или человек); (б) и (а) у DEX без известного кошелька — карантин монеты через
//! quarantine::claim (причина того же начала «<сделка>: перевод …», что у transfer_watch::slow — владелец карантина —
//! сделка из причины, снимает её зачисление). Журнал core.transfer_unread и Telegram (risk.stop с «Снять паузу»,
//! route.quarantine_in с «Снять карантин») — только если остановка новая; сырой ответ сюда не пишется (он — в строке
//! core.transfer круга, правка 15 критика v1). Новых событий нет.
//! Кто вызывает: core/transfer_unread.rs (apply).
//! От чего зависит: auto_pause.rs, deposit_unread_open.rs, quarantine.rs, risk.rs (publish), transfer_credit.rs (Leg),
//! notify (acts, human), deps.rs, engine.rs.
//! Настройки: нет.

use chrono::Utc;
use serde_json::json;

use crate::gateway::errors::GatewayError;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::auto_pause::Kind;
use super::engine::{Core, lk};
use super::transfer_credit::Leg;

/// Что делает: случай (а) у биржи — пауза площадки DepositUnread и учёт перевода (одним захватом замка).
/// Принимает: ядро, перевод, ошибку. Ошибок нет.
pub(super) async fn pause(core: &Core, leg: &Leg<'_>, e: &GatewayError) {
    let why = format!(
        "{}: запись депозита {} с хешем перевода найдена, но не разобрана: {}",
        leg.deal, leg.asset.ticker, e.message
    );
    let fresh = {
        let mut r = lk(&core.inner.risk);
        let fresh = super::auto_pause::pause_venue(
            &mut r,
            leg.to,
            why.clone(),
            Kind::DepositUnread,
            Utc::now(),
        );
        super::deposit_unread_open::register(&mut r, leg.to, &leg.tx, leg.deal);
        fresh
    };
    super::risk::publish(core);
    let deps = &core.inner.deps;
    let data = json!({"deal": leg.deal, "tx": leg.tx, "sign": "hash", "action": "venue_pause", "fresh": fresh});
    deps.log(
        Level::Warn,
        "core.transfer_unread",
        Some(&leg.to.0),
        &why,
        Some(data),
    )
    .await;
    if !fresh {
        return;
    }
    let to = h::venue(&leg.to.0);
    let tg = h::Msg::new(h::STOP, format!("Пауза {to}: запись депозита не разобрана"))
        .line(format!("{} → {to}", leg.asset.ticker))
        .kv("Транзакция", &leg.tx)
        .reason(&e.message)
        .line(format!(
            "Новые сделки с {to} не открываются, идущие продолжаются. Пауза снимется сама, когда зачислятся все \
             переводы, которые её поставили; или «Снять паузу»"
        ))
        .todo(format!(
            "проверить депозит на бирже; пока разбор не исправлен, следующий перевод на {to} зависнет так же и снова \
             поставит паузу; перевод, который так и не зачислится, держит паузу до «Снять паузу»"
        ))
        .id(leg.deal)
        .render();
    let acts = vec![crate::notify::acts::resume_venue(&leg.to.0)];
    deps.notify_acts("risk.stop", Some(&leg.to.0), &tg, acts)
        .await;
}

/// Что делает: карантин монеты (случай (а) у DEX или повтор вида (б)) через quarantine::claim — причина с тем же
/// началом «<сделка>: перевод …», что у transfer_watch::slow (владелец — сделка из причины). Монета уже в карантине —
/// ничего. Принимает: ядро, перевод, ошибку, хеш найден. Ошибок нет.
pub(super) async fn quarantine(core: &Core, leg: &Leg<'_>, e: &GatewayError, found: bool) {
    let text = format!(
        "{}: перевод {} на {} — ответ о депозите не разобран: {} — монета в карантине",
        leg.deal, leg.asset.ticker, leg.to.0, e.message
    );
    if !super::quarantine::claim(core, leg.asset, text.clone()) {
        return;
    }
    let deps = &core.inner.deps;
    let sign = if found { "hash" } else { "repeat" };
    let data = json!({"deal": leg.deal, "tx": leg.tx, "sign": sign, "action": "quarantine"});
    deps.log(
        Level::Warn,
        "core.transfer_unread",
        Some(&leg.to.0),
        &text,
        Some(data),
    )
    .await;
    let to = h::venue(&leg.to.0);
    let tg = h::Msg::new(h::WARN, "Монета на паузе: площадка отвечает о депозите непонятно")
        .line(format!("{} → {to}", leg.asset.ticker))
        .kv("Транзакция", &leg.tx)
        .reason(&e.message)
        .line(
            "Кнопка снимет карантин только до следующего круга опроса: пока ответ не читается, карантин вернётся",
        )
        .todo("проверить депозит на площадке")
        .id(leg.deal)
        .render();
    let acts = vec![crate::notify::acts::release_quarantine(
        &super::quarantine::id_of(leg.asset),
        &leg.asset.ticker,
    )];
    deps.notify_acts("route.quarantine_in", Some(&leg.to.0), &tg, acts)
        .await;
}
