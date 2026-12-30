//! Файл: core/relay_owner.rs
//! Что делает: решение 394 (ревью 4 t179; записка 269, п. 14) — сделка, которой принадлежит перегон USDT, по ID
//! перегона. Перегон выручки сделки идёт со своим ID: «<сделка>u» (шаг закрытия, cash_return_job.rs), «<сделка>u<n>»
//! (повтор n, cash_return_retry.rs), «<сделка>m<мс>» («Перегнать», manual_cash.rs), «<сделка>up<n>» и
//! «<сделка>m<мс>up<n>» (куски общего возврата группы, cash_return_pieces.rs). Было (факт кода): газ неудачных попыток
//! перегона из кошелька DEX (deal_gas::charge_closed) искал сделку по ID перегона целиком и не находил её — газ
//! писался в журнал «сделки нет», в итог сделки не входил. Теперь: точное совпадение (как раньше), иначе — самый
//! длинный ID сделки, после которого идёт только суффикс одного из видов выше. Ручной перевод USDT (cash_transfer.rs,
//! «tu<время>») ни одной сделке не принадлежит. Общее для всех направлений и площадок.
//! Решение 770: вторая и следующие части возврата на той же площадке — номер перед прежним видом: «<сделка>v2u», «<сделка>v2u3»,
//! «<сделка>v2m<мс>», «<сделка>v2up2»; обмен валют на кошельке DEX — «<сделка>x1», «<сделка>v2x1». Прежний разбор спрашивается первым,
//! и его ответ не меняется.
//! Кто вызывает: deal_gas.rs (charge_closed); cash_return_hold.rs (решение 405: ушедший вывод части, свой резерв перегона); cash_accepted.rs
//! (чья часть); withdraw_after.rs; cash_return_{job,attempt,pieces}.rs (ID перегона); тесты.
//! От чего зависит: cash_return_parts.rs (Spot).
//! Настройки: нет.

use super::cash_return_parts::Spot;
use super::types::VenueId;

/// Новый вид после ID сделки (решение 770): номер части и обмен ли это.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tail {
    /// None — первая часть.
    pub no: Option<u32>,
    pub swap: bool,
}

/// Разбирает только новые виды: «v<номер>» + прежний вид, «x<цифры>», «v<номер>x<цифры>». Прежний вид без номера — None: на него отвечает
/// suffix_ok. Номер — с 2, без нулей впереди: первая часть номера не имеет. Ошибок нет.
pub(super) fn new_suffix(s: &str) -> Option<Tail> {
    let (no, rest) = match s.strip_prefix('v') {
        Some(t) => {
            let end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
            let no = t[..end].parse::<u32>().ok().filter(|n| *n >= 2 && !t.starts_with('0'))?;
            (Some(no), &t[end..])
        }
        None => (None, s),
    };
    let swap = rest.strip_prefix('x').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (swap || (no.is_some() && suffix_ok(rest))).then_some(Tail { no, swap })
}

/// ID перегона части: сделка, номер части (у первой нет — вид прежний), метка попытки («u», «u3», «m…», «up2»). Ошибок нет.
pub fn relay_id(deal: &str, no: Option<u32>, tag: &str) -> String {
    match no {
        None => format!("{deal}{tag}"),
        Some(n) => format!("{deal}v{n}{tag}"),
    }
}

/// Место части, которую перегоняет `relay` с площадки `from`. ID прежнего вида — первая часть. Ошибок нет.
pub fn spot(deal: &str, relay: &str, from: &VenueId) -> Spot {
    let tail = relay.strip_prefix(deal).filter(|s| !suffix_ok(s)).and_then(new_suffix);
    Spot { at: from.clone(), no: tail.and_then(|t| t.no) }
}

/// Что делает: суффикс ID перегона после ID сделки — один из видов шапки: «u», «u<цифры>», «up<цифры>», и любой из них
/// (или пусто) после «m<цифры>». Принимает: суффикс. Возвращает: true — суффикс перегона сделки. Ошибок нет.
fn suffix_ok(s: &str) -> bool {
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    let rest = match s.strip_prefix('m') {
        Some(t) => {
            let end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
            if end == 0 {
                return false;
            }
            let after = &t[end..];
            if after.is_empty() {
                return true;
            }
            after
        }
        None => s,
    };
    match rest.strip_prefix('u') {
        Some("") => true,
        Some(t) => match t.strip_prefix('p') {
            Some(n) => digits(n),
            None => digits(t),
        },
        None => false,
    }
}

/// Что делает: решение 405 (t191) — перегон USDT `relay` принадлежит сделке `deal` (ID сделки + суффикс перегона; сам
/// ID сделки — перевод монеты сделки, не перегон; обмен валют — тоже). Принимает: ID сделки, ID перевода. Ошибок нет.
pub fn is_relay(deal: &str, relay: &str) -> bool {
    relay.strip_prefix(deal).is_some_and(|s| suffix_ok(s) || new_suffix(s).is_some_and(|t| !t.swap))
}

/// Что делает: ID сделки, которой принадлежит перегон `id`. Принимает: ID сделок учёта, ID перегона. Возвращает:
/// точное совпадение, иначе самый длинный ID сделки, за которым суффикс перегона (suffix_ok); такой нет — самый длинный, за которым
/// новый вид (new_suffix); None — перегон вне сделки. Ошибок нет.
pub fn owner<'a>(deals: impl Iterator<Item = &'a String>, id: &str) -> Option<String> {
    let mut best: Option<&String> = None;
    let mut new: Option<&String> = None;
    for k in deals {
        if k == id {
            return Some(k.clone());
        }
        if let Some(s) = id.strip_prefix(k.as_str())
            && suffix_ok(s)
            && best.is_none_or(|b| k.len() > b.len())
        {
            best = Some(k);
        }
        if let Some(s) = id.strip_prefix(k.as_str())
            && new_suffix(s).is_some()
            && new.is_none_or(|b| k.len() > b.len())
        {
            new = Some(k);
        }
    }
    best.or(new).cloned()
}
