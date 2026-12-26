//! Файл: core/return_ours.rs
//! Что делает: решение 681 — сколько своих монет у сделки на кошельке перед повторным выбором выхода. Вынесено из return_again.rs без изменений при
//! слиянии с решением 682 (предел 200 строк, tests/return_depth_guard_682.rs).
//! Кто вызывает: return_again.rs (run). От чего зависит: remain_read.rs, remain_others.rs (own_qty), manual_halted.rs (on_hand), native.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::deal::Deal;
use super::engine::Core;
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
