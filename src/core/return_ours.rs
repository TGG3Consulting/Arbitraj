//! Файл: core/return_ours.rs
//! Что делает: решение 681 — сколько своих монет у сделки на кошельке перед повторным выбором выхода. Вынесено из return_again.rs без изменений при
//! слиянии с решением 682 (предел 200 строк, tests/return_depth_guard_682.rs).
//! on_hand — монеты перед новым «Перегоном»: общее для решений 681 и 685 (перенесено из return_again.rs run без изменений).
//! Кто вызывает: return_again.rs (run), withdraw_closed.rs, withdraw_closed_wait.rs. От чего зависит: remain_read.rs, remain_others.rs
//! (own_qty), manual_halted.rs (on_hand, set_qty), native.rs, sell_fact.rs (need), closed_late.rs (counted), relay_here.rs (place), ledger.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::deal::{Deal, Step};
use super::engine::Core;
use super::relay_here::Place;
use super::remain_others::{Own, own_qty};

/// Что делает: сколько монет сделки на месте. Чужие на том же кошельке — других сделок и взятые человеком — вычитаются (remain_others.rs
/// own_qty): иначе они скрыли бы недостачу, и перегон увёз бы их. Чтение баланса одно; продажа другой сделки с этого счёта сначала
/// кончается (credit_lock.rs). У монеты газа — on_hand: там резерв на газ. Принимает: ядро, сделку. Возвращает: количество не больше
/// учёта и заметку о чужих. Ошибки: пусто, всё чужое, баланс не прочитан.
pub(super) async fn ours(core: &Core, deal: &Deal) -> Result<(Decimal, Option<String>), String> {
    let (at, a) = (&deal.at, deal.held_asset());
    if super::native::is_native(core, a) {
        return super::manual_halted::on_hand(core, deal, at, a, deal.qty).await;
    }
    let (fact, others) = super::remain_read::read(core, deal).await;
    let fact = fact?;
    let foreign = || format!("из {fact} {} на {} чужие {}: {}", a.ticker, at.0, others.qty, others.words.join("; "));
    match own_qty(deal.qty, fact, &others) {
        Own::Qty(q) if q > Decimal::ZERO => Ok((q, (q < deal.qty && others.qty > Decimal::ZERO).then(foreign))),
        Own::Qty(_) => Err(format!("на {} нет свободных {} — если продали сами, нажмите «Продано вручную»", at.0, a.ticker)),
        Own::Human => Err(format!("своих нет, {}", foreign())),
    }
}

/// Что делает: монеты сделки на месте перед новым выбором выхода. На бирже факт счёта и долю сделки прочитает сам «Перегон»
/// (sell_fact::before); у DEX и монеты газа — здесь. Принимает: ядро, сделку, почему выбираем заново. Возвращает: сделку с количеством;
/// None — она закрыта прежней продажей или остановлена: монет нет, баланс не прочитан. Ошибок нет.
pub(super) async fn on_hand(core: &Core, mut deal: Deal, why: &str) -> Option<Deal> {
    if super::sell_fact::need(core, &deal) {
        return Some(deal);
    }
    let hand = Box::pin(ours(core, &deal)).await;
    // Решение 670: монет меньше учёта — могла войти прежняя закрытая продажа: засчитать её, а не везти остаток. Попыток не было — без запросов.
    let whole = hand.as_ref().is_ok_and(|(q, _)| *q >= deal.qty);
    if !whole && super::closed_late::counted(core, &deal).await {
        return None;
    }
    match super::relay_here::place(why, hand) {
        Place::SellHere(q, note) => {
            let same = q == deal.qty && note.is_none();
            super::manual_halted::set_qty(&mut deal, q, note);
            if !same {
                super::ledger::save(core, &deal).await;
            }
            Some(deal)
        }
        Place::Halt(text) => {
            super::ledger::finish(core, &mut deal, Step::Halted, &text).await;
            None
        }
    }
}
