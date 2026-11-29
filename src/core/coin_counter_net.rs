//! Файл: core/coin_counter_net.rs
//! Что делает: аудит rest_02, п. 0б — встречная сделка (решение 405, ответ Тиграна на Н1, coin_counter.rs) той же
//! монеты БИРЖИ из другой сети. Замок монеты (inner.active, inner.rides) — по CoinKey::of с сетью: сделки одной монеты в
//! разных сетях друг друга не ждут (решение 416). Но остаток на бирже один на тикер биржи (coin_account.rs): сделка
//! BSC BingX → DEX и сделка Base DEX → BingX по одному тикеру BingX кладут монеты на один счёт — та же опасность Н1
//! (сверка min(учёт, факт) одной продаст монеты другой). Поэтому: идёт сделка монеты другой сети (её CoinKey::of другой),
//! она встречная (покупает там, где новая продаёт, или продаёт там, где новая покупает), и на этой общей площадке —
//! биржа с тем же ключом счёта (coin_account::key) — новая сделка не входит.
//! Какие сделки «идут» (факт кода): запись в учёте ядра с шагом покупки, перевода, продажи, застрявшей монеты или
//! ожидания человека (ledger::open ставит запись до покупки, после admit) — как у одной сети: до учёта покупки монета
//! занята целиком (active), после — в идущих (rides). Окно между admit и ledger::open (предпроверка) записи ещё нет —
//! записано в docs/TASKS.md.
//! Действует всегда, при любом exec.top_up: у одной сети встречную при «нет» и так не пускает замок монеты.
//! Площадки DEX сюда не входят: у каждой сети своя площадка DEX (решение 430) — общей DEX у сделок разных сетей нет.
//! Кто вызывает: coin_ride.rs (admit).
//! От чего зависит: coin_account.rs, coin_key.rs, trade_ops.rs (вид площадки), deal.rs, deal_words.rs, notify/human.rs,
//! engine.rs, core/types.
//! Настройки: нет (базовое поведение).

use crate::core::types::{Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::notify::human as hu;

use super::coin_key::CoinKey;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что делает: идёт ли сделка (шапка). Принимает: сделку. Ошибок нет.
fn running(x: &Deal) -> bool {
    matches!(
        x.step,
        Step::Buying | Step::Transfer | Step::Selling | Step::Stuck | Step::WaitingHuman
    )
}

/// Что делает: общая биржа встречных сделок с одним счётом монеты. Принимает: ядро, новое направление, идущую сделку.
/// Возвращает: (биржа, что сделала бы новая); None — общей биржи с одним ключом счёта нет. Ошибок нет.
fn shared_cex(core: &Core, d: &Direction, x: &Deal) -> Option<(VenueId, String)> {
    let t = &d.asset.ticker;
    let o = &x.direction;
    let pairs = [
        (o.sell_on == d.buy_on).then(|| {
            (
                d.buy_on.clone(),
                format!(
                    "купила бы {t} на {}, где встречная его продаёт",
                    hu::venue(&d.buy_on.0)
                ),
            )
        }),
        (o.buy_on == d.sell_on).then(|| {
            (
                d.sell_on.clone(),
                format!(
                    "продала бы {t} на {}, где встречная его купила",
                    hu::venue(&d.sell_on.0)
                ),
            )
        }),
    ];
    pairs.into_iter().flatten().find(|(v, _)| {
        matches!(super::trade_ops::kind(core, v), Ok(VenueKind::Cex))
            && super::coin_account::key(v, &o.asset) == super::coin_account::key(v, &d.asset)
    })
}

/// Что делает: встречная идущая сделка монеты биржи из другой сети (шапка). Принимает: ядро, новое направление.
/// Возвращает: причину отказа (журнал core.start_refused через Start::Busy); None — таких нет. Ошибок нет.
/// Замок: deals (коротко; вызывать без замка deals — coin_ride::admit держит только active).
pub fn check(core: &Core, d: &Direction) -> Option<String> {
    let own = CoinKey::of(&d.asset);
    let deals = lk(&core.inner.deals);
    for x in deals.values() {
        if !running(x) || CoinKey::of(&x.direction.asset) == own {
            continue;
        }
        let Some((v, how)) = shared_cex(core, d, x) else {
            continue;
        };
        let words = super::deal_words::deal(core, x);
        return Some(format!(
            "новая сделка {} не начата: идёт встречная {words} (та же монета биржи {}, другая сеть). Новая {how}, и у них \
             один счёт на бирже {} — монеты двух сделок легли бы вместе, и при сверке остатка одна могла бы продать монеты \
             другой. Бот подождёт: когда сделка {} закончится, это направление снова торгуется. Делать ничего не нужно \
             (решение 405, аудит rest_02)",
            super::deal_words::route(d),
            hu::venue(&v.0),
            hu::venue(&v.0),
            x.id
        ));
    }
    None
}
