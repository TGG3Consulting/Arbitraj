//! Файл: core/wallet_causes.rs
//! Что делает: решение 618 — у паузы кошелька DEX (Risk.wallet_paused, wallet_pause.rs) может быть несколько причин сразу:
//! расхождение сверки (reconcile_wallet.rs), откаты циклов подряд (cycle_errors.rs), неразобранная квитанция
//! (wallet_unread.rs). Запись одна, причины — в `why` через «; также: » (как у паузы площадки, auto_pause.rs): все видны
//! на экране и в отказах. Раньше вторая причина терялась, и снятие первой пускало кошелёк в торговлю.
//! Решение 638-2: причину «откаты циклов подряд» видят только круги DEX ↔ DEX (seen): сделки «биржа ↔ DEX» и перегон этим же
//! кошельком идут. Прочие причины общие.
//! Вид причины — текст до первого двоеточия; у одного вида остаётся первая запись. Человек снимает запись целиком.
//! Кто вызывает: core/{reconcile_wallet, cycle_errors, wallet_unread, risk, wallet_pause}.rs.
//! От чего зависит: wallet_pause.rs (WalletPause), risk.rs (Risk).
//! Настройки: нет.

use super::risk::Risk;
use super::wallet_pause::WalletPause;

/// Разделитель причин.
const ALSO: &str = "; также: ";

/// Хвост текста о снятии одной причины, когда остались другие.
pub const STAYS: &str = "; кошелёк ещё на паузе по другой причине";

/// Вид причины. Ошибок нет.
fn kind(why: &str) -> &str {
    why.split(':').next().unwrap_or(why)
}

/// Есть ли у паузы причина, подходящая под `ours`. Ошибок нет.
pub fn any(p: &WalletPause, ours: impl Fn(&str) -> bool) -> bool {
    p.why.split(ALSO).any(ours)
}

/// Пауза глазами операции: круга (`circle`) — все причины, прочих — без откатов кругов (см. шапку). Возвращает: паузу с этими
/// причинами; None — операцию она не касается. Ошибок нет.
pub fn seen(p: &WalletPause, circle: bool) -> Option<WalletPause> {
    let ours = |w: &&str| circle || !w.starts_with(super::cycle_errors::WHY);
    let why: Vec<&str> = p.why.split(ALSO).filter(ours).collect();
    (!why.is_empty()).then(|| WalletPause { why: why.join(ALSO), ..p.clone() })
}

/// Что делает: ставит паузу или дописывает новую причину к стоящей. Вызывать под замком риска. Принимает: состояние риска,
/// ключ паузы, паузу с одной причиной. Возвращает: true — причины этого вида не было. Ошибок нет.
pub fn put(r: &mut Risk, id: &str, p: WalletPause) -> bool {
    let Some(old) = r.wallet_paused.get_mut(id) else {
        r.wallet_paused.insert(id.to_string(), p);
        return true;
    };
    if any(old, |w| kind(w) == kind(&p.why)) {
        return false;
    }
    old.why = format!("{}{ALSO}{}", old.why, p.why);
    true
}

/// Что делает: снимает причины, подходящие под `ours`; других нет — пауза снята. Вызывать под замком риска. Принимает:
/// состояние риска, ключ паузы, признак своей причины. Возвращает: паузу со снятыми причинами и остаётся ли кошелёк на
/// паузе; None — таких причин нет. Ошибок нет.
pub fn lift(r: &mut Risk, id: &str, ours: impl Fn(&str) -> bool) -> Option<(WalletPause, bool)> {
    let p = r.wallet_paused.get(id)?.clone();
    let (gone, left): (Vec<&str>, Vec<&str>) = p.why.split(ALSO).partition(|w| ours(w));
    if gone.is_empty() {
        return None;
    }
    let why = gone.join(ALSO);
    let stays = !left.is_empty();
    if stays {
        r.wallet_paused.get_mut(id)?.why = left.join(ALSO);
    } else {
        r.wallet_paused.remove(id);
    }
    Some((WalletPause { why, ..p }, stays))
}
