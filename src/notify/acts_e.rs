//! Файл: notify/acts_e.rs
//! Что делает: решение 408 (t193) — кнопки действий тревог «e:<что>.<данные>» (путь notify::acts::e; вынесено из
//! acts.rs — размер файла). Данные — только «что и где»; остальное читает нажатие (notify/press_event.rs,
//! press_event_money.rs). Кошелька нет — «-». Предел 64 байта проверяет acts::keyboard при сборке клавиатуры.
//! Кто вызывает: core (места тревог), notify/menu_waits.rs, notify/mirror_view.rs.
//! От чего зависит: notify/acts.rs (Act, act), notify/human.rs (имя площадки).
//! Настройки: нет.

use super::acts::{Act, act};

/// «Снять очередь кошелька» (send.queue_halted) — e:qh.<площадка>.<кошелёк или ->.
pub fn release_queue(venue: &str, wallet: Option<&str>, who: &str) -> Act {
    act(
        format!("Снять очередь {who}"),
        format!("e:qh.{venue}.{}", wallet.unwrap_or("-")),
    )
}

/// Решение 497 (spec-T Б): «Купить газ: <биржа>» — e:gb.<биржа>.<кошелёк>.<площадка DEX>.
pub fn buy_gas(cex: &str, wallet: &str, dex: &str) -> Act {
    act(format!("Купить газ: {}", super::human::venue(cex)), format!("e:gb.{cex}.{wallet}.{dex}"))
}

/// Аудит 4 N1: «Проверено, снять» покупки или вывода газа с неизвестным исходом — e:gk.<кошелёк>.
pub fn gas_checked(wallet: &str) -> Act {
    act("Проверено, снять", format!("e:gk.{wallet}"))
}

/// Решение 497 (spec-T Б): «Повторить вывод» купленного газа — e:rw.<биржа>.<кошелёк>.<площадка DEX>.
pub fn retry_gas_withdraw(cex: &str, wallet: &str, dex: &str) -> Act {
    act("Повторить вывод", format!("e:rw.{cex}.{wallet}.{dex}"))
}

/// «Отменить ожидание» ручного действия (решение 405) — e:wc.<ID ожидания>.
pub fn cancel_wait(id: &str, what: &str, coin: &str) -> Act {
    act(
        format!("Отменить ожидание «{what}» {coin}"),
        format!("e:wc.{id}"),
    )
}

/// «Открыть сделку <ID>» — e:od.<ID сделки>.
pub fn open_deal(id: &str) -> Act {
    act(format!("Открыть сделку {id}"), format!("e:od.{id}"))
}

/// Перевод USDT с заполненными откуда / куда / сколько — e:tu.<откуда>.<куда>.<сумма>.
pub fn transfer(from: &str, to: &str, amount: &str, title: &str) -> Act {
    act(title, format!("e:tu.{from}.{to}.{amount}"))
}

/// «Перевести USDT сюда» — выбор «Откуда» при выбранном «Куда» — e:tt.<куда>.
pub fn transfer_to(to: &str, label: &str) -> Act {
    act(format!("Перевести USDT на {label}"), format!("e:tt.{to}"))
}

/// «Продать» (SellBalance, торговый счёт биржи) — e:sb.<биржа>.<тикер биржи>.
pub fn sell(venue: &str, ticker: &str) -> Act {
    act(
        format!("Продать {ticker} на {}", super::human::venue(venue)),
        format!("e:sb.{venue}.{ticker}"),
    )
}

/// «Развернуть исполнитель» кошелька — e:xd.<площадка>.<кошелёк>. Нажимает только человек.
pub fn deploy_executor(venue: &str, wallet: &str, name: &str) -> Act {
    act(
        format!("Развернуть исполнитель «{name}»"),
        format!("e:xd.{venue}.{wallet}"),
    )
}

/// «Открыть вход монеты» с биржи (coin.entry_blocked_venues) — e:oe.<биржа>.<id монеты коротко>.
pub fn open_entry(venue: &str, coin: &str, label: &str) -> Act {
    act(
        format!("Открыть вход {label} с {}", super::human::venue(venue)),
        format!("e:oe.{venue}.{}", short_coin(coin)),
    )
}

/// «Убрать из чёрного списка» (coin.blocked) — e:ub.<id монеты коротко>.
pub fn unblacklist(coin: &str, label: &str) -> Act {
    act(
        format!("Убрать {label} из чёрного списка"),
        format!("e:ub.{}", short_coin(coin)),
    )
}

/// TASKS T487-04: id монеты в данных кнопки без «0x» у адреса («0x…@arbitrum» 51 знак + «e:oe.poloniex.» = 65 байт >
/// 64): «<40 hex>[@сеть]». Иное (тикер) — как есть. Обратно — full_coin. Ошибок нет.
pub fn short_coin(coin: &str) -> &str {
    match coin.strip_prefix("0x") {
        Some(rest) if hex40(rest) => rest,
        _ => coin,
    }
}

/// Id монеты из данных кнопки: короткий адрес — снова с «0x»; старый вид («0x…») и тикер — как есть. Ошибок нет.
pub fn full_coin(data: &str) -> String {
    if hex40(data) { format!("0x{data}") } else { data.to_string() }
}

/// Начинается с 40 шестнадцатеричных знаков, дальше — конец или «@сеть». Ошибок нет.
fn hex40(s: &str) -> bool {
    s.len() >= 40
        && s.as_bytes()[..40].iter().all(u8::is_ascii_hexdigit)
        && (s.len() == 40 || s.as_bytes()[40] == b'@')
}
