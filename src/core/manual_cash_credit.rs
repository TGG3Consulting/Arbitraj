//! Файл: core/manual_cash_credit.rs
//! Что делает: решение 236, дополнение п. 2 (техлид 09.11 по поручению Тиграна) — «Перегнано вручную» спрашивает, сколько
//! USDT зачислено на площадке покупки (ответ человека числом, как в «Продано вручную»): кнопка с вводом и разбор
//! ответа. Затраты возврата части = сумма части − зачислено (deal_return_cost.rs part_cost); «-» — человек не знает.
//! Решение 611: кнопка «Перегнать»; перевод мог уйти (поле записи, cash_return_state/doubt.rs) — «Не ушёл — перегнать» с
//! вторым подтверждением: сумма, откуда, куда.
//! Кто вызывает: core/manual_cash.rs (запись «USDT не вернулись», команда UsdtReturnedManually).
//! От чего зависит: manual_rows.rs (btn), core/types (ManualAction, ManualButton), cash_return_state/doubt.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{ManualAction as A, ManualButton, SecondAsk};
use crate::notify::human::venue;

use super::cash_return::{LITTLE, TOGETHER};
use super::cash_return_state::{CHECK, Why, doubt};
use super::engine::{Core, lk};
use super::manual_rows::btn;

/// Отказ «Перегнать» без второго подтверждения (или запись с тех пор другая).
pub const NEED: &str = "прошлый перевод мог уйти — проверьте обе площадки; не ушёл — нажмите «Не ушёл — перегнать» и подтвердите второй раз";

/// Отказ «Перегнать» без второго подтверждения, когда дойдёт меньше минимума депозита. Принимает: сколько дойдёт и минимум — словами (small). Ошибок нет.
pub fn need_sure(words: &str) -> String {
    format!("{words} — сумма может пропасть; всё равно перегнать — нажмите «Перегнать» и подтвердите второй раз")
}

/// Что делать человеку — в извещении и хронологии. Принимает: причину и мог ли перевод уйти. Ошибок нет.
pub fn by_hand(why: Why) -> String {
    if why.maybe {
        "Перевод мог уйти: сначала проверьте обе площадки, второй раз не переводите вслепую".into()
    } else if why.text.contains(LITTLE) {
        format!("Деньги на месте: {TOGETHER}, и нажмите «Перегнано вручную», или оставьте на бирже")
    } else {
        "Перегоните на площадку покупки вручную".into()
    }
}

/// Решение 770: дойдёт ли эта часть сейчас меньше минимума депозита — словами, для второго подтверждения «Перегнать». Части общего возврата группы едут кусками: судим по первому
/// (куски равны). Сейчас минимум не известен, а бот не отправил часть именно из-за него, — переспросить всё равно. None — спрашивать нечего. Только память. Ошибок нет.
pub(super) fn small(core: &Core, d: &super::deal::Deal, p: &super::cash_return_state::UsdtReturn) -> Option<String> {
    let (at, to) = (p.spot().at, &d.direction.buy_on);
    if at == *to {
        return None;
    }
    let own = super::cex_net::Own::Coin(super::cex_net::of_deal(&core.inner.deps.settings, d));
    let cur = super::cash_return_drift::own(core, d, (&at, to), p.cur());
    let cargo = super::cash_return::Cargo { own, cur: cur.as_deref() };
    let pieces = d.group.as_ref().map(|_| super::coin_group_flush::return_parts(core, &at, to, p.amount(), cargo).1);
    let sum = pieces.and_then(|all| all.first().map(|x| x.1)).unwrap_or_else(|| p.amount());
    let had = || {
        let refused = matches!(p.label(), super::cash_return_state::Label::Lost { why, .. } if why.contains(LITTLE));
        refused.then(|| format!("бот не отправил {} из-за минимума депозита {}", sum.normalize(), venue(&to.0)))
    };
    super::cash_return::less(core, (&at, to), sum, cargo).or_else(had)
}

/// Решение 587: кнопка «Перегнать» и что делать. Перевод мог уйти (прерван перезапуском, исход неизвестен) — не «Перегнать»,
/// а сначала проверить: второй перевод забрал бы чужие деньги площадки. Принимает: мог ли перевод уйти.
/// Возвращает: (надпись кнопки, что делать). Ошибок нет.
pub fn retry_words(maybe: bool) -> (&'static str, String) {
    if maybe {
        let todo = format!("{CHECK}: ушёл — «Перегнано вручную», не ушёл — «Не ушёл — перегнать»");
        return ("Не ушёл — перегнать", todo);
    }
    ("Перегнать", "«Перегнать» или, если перевели сами, «Перегнано вручную»".into())
}

/// Строка хронологии о затратах возврата по ответу человека. Принимает: сумму части, сколько зачислено. Ошибок нет.
pub fn cost_words(amount: Decimal, credited: Option<Decimal>) -> String {
    match credited {
        Some(c) => format!("зачислено {c} USDT, затраты возврата {} USDT — в итоге сделки", amount - c),
        None => "зачисление не указано — затраты возврата неизвестны, в итог не вошли".into(),
    }
}

/// Метка записи части для второго подтверждения (решение 611) — когда исход прошлого вывода выяснен самим ботом.
pub fn token_of(core: &Core, key: &str) -> Option<i64> {
    let (id, part) = super::cash_return_parts::parse(key);
    let deals = lk(&core.inner.deals);
    let d = deals.get(id)?;
    super::cash_return_parts::by_key(d, part.as_ref()).map(|p| doubt::token(d, p.spot()))
}

/// Кнопка возврата части. Перевод мог уйти (`token` — метка записи) или дойдёт меньше минимума депозита (`small` — сколько дойдёт) — второе подтверждение; команда без него
/// отклоняется. Это два разных согласия: нужны оба — вопрос называет оба. Принимает: ключ части, id сделки, (где лежат, куда), (сумму, монету), приписку о вводе человека,
/// (метку, малую сумму), недоступность.
pub fn retry_button(
    key: &str,
    id: &str,
    (v, to): (&str, &str),
    (sum, unit): (Decimal, &str),
    human: &str,
    (token, small): (Option<i64>, Option<String>),
    block: Option<String>,
) -> ManualButton {
    let act = |not_sent, small| A::UsdtRetry { deal_id: key.to_string(), not_sent, small };
    let (a, b) = (venue(v), venue(to));
    let ask = match token {
        None => format!("Перегнать {unit} сделки {id} с {v} на {to}? Сумма — {sum} (выручка этой части; свободно меньше — перегон не отправится).{human}"),
        Some(_) => format!("Перевод {sum} {unit} сделки {id} с {a} на {b} мог уйти. Вы проверили {a} и {b}, и он не ушёл?{human}"),
    };
    let mut out = btn("usdt_retry", retry_words(token.is_some()).0, act(None, false), ask, block, false);
    let risk = token.map_or("", |_| " Если прошлый перевод ушёл, эти деньги уйдут второй раз.");
    let less = small.as_ref().map(|words| format!(" {words} — сумма может пропасть.")).unwrap_or_default();
    out.second = (token.is_some() || small.is_some()).then(|| SecondAsk {
        action: act(token, small.is_some()),
        question: format!("Второе подтверждение: перегнать {sum} {unit} с {a} на {b}?{risk}{less}"),
    });
    out
}

/// Кнопка «Перегнано вручную» с вводом (решение 236, дополнение п. 2, техлид 09.11): бот спрашивает, сколько USDT
/// зачислено на площадке покупки — ответ человека числом, как в «Продано вручную»; затраты возврата части = сумма части
/// − зачислено — в итог сделки. «-» — человек не знает: затраты в итог не входят, пометка. Принимает: ключ части, id
/// сделки, (где лежат, куда), сумму части (округлённую для текста), монету части (аудит Base/Ethereum — монета площадки,
/// где лежат, quote_unit::of). Ошибок нет.
pub fn button(
    key: &str,
    id: &str,
    (v, to): (&str, &str),
    sum: Decimal,
    unit: &str,
) -> ManualButton {
    let mut b = btn(
        "usdt_manual",
        "Перегнано вручную",
        A::UsdtReturnedManually {
            deal_id: key.to_string(),
            usdt: None,
        },
        format!(
            "Отметить, что {sum} {unit} сделки {id} вы перевели с {v} на {to} сами? Зачислено: {{usdt}} {unit} («-» — не знаете). Запись закроется, бот этот возврат больше не делает; затраты возврата (сумма части − зачислено) войдут в итог сделки."
        ),
        None,
        true,
    );
    b.input = Some(format!(
        "Сколько {unit} зачислено на {to}? Сумма части {sum} {unit} с {v}; затраты возврата = {sum} − зачислено войдут в итог сделки. Не знаете — введите «-»: затраты в итог не войдут."
    ));
    b
}

/// Ответ «сколько зачислено» (решение 236, дополнение п. 2). Принимает: ввод (None или «-» — не знает), сумму части.
/// Возвращает: Ok(None) — не знает; Ok(Some(зачислено)). Ошибки: не число, меньше нуля, больше суммы части (затраты
/// стали бы отрицательными — итог вырос бы без факта) — причина и просьба проверить.
pub fn parse(usdt: Option<&str>, amount: Decimal) -> Result<Option<Decimal>, String> {
    let Some(u) = usdt.map(str::trim).filter(|u| !u.is_empty() && *u != "-") else {
        return Ok(None);
    };
    let c: Decimal = u
        .replace(',', ".")
        .parse()
        .map_err(|_| format!("«{u}» — не число USDT; введите сумму зачисления или «-»"))?;
    if c < Decimal::ZERO {
        return Err(format!("зачислено {c} USDT — меньше нуля; проверьте сумму"));
    }
    if c > amount {
        return Err(format!(
            "зачислено {c} USDT больше суммы части {amount} USDT — так быть не может (затраты возврата стали бы отрицательными); проверьте сумму"
        ));
    }
    Ok(Some(c))
}
