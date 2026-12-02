//! Файл: core/card_text.rs
//! Что делает: текст карточки сигнала (решение 74) для журнала и Telegram (deal.candidate, episode.opened): монета,
//! контракт и сеть монеты (суммы стакана и пула — в расчётной монете своей площадки), где купить и продать, количество и средние цены, стакан и пулы с ликвидностью в полосе, прибыль на бюджете,
//! максимальный объём и прибыль без бюджета с причиной края поиска, ссылки (или «шаблон ссылки не задан»).
//! Кто вызывает: core/candidates.rs, core/episode_run.rs.
//! От чего зависит: card.rs, card_book.rs, card_links.rs, size_max.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::Side;

use super::card::{Card, RouteView};

/// Число для текста: 6 знаков после точки без хвостовых нулей. Ошибок нет.
fn n(v: Decimal) -> String {
    v.round_dp(6).normalize().to_string()
}

/// Строка маршрута DEX (решения 80, 84): режим, исполнимость как есть, доли сплита с ожидаемым выходом и amountOutMin.
/// Ошибок нет.
fn route_line(title: &str, r: &RouteView) -> String {
    let exec = if r.executable {
        "исполним как есть".to_string()
    } else {
        format!(
            "НЕ исполним как есть: {}",
            r.exec_note.as_deref().unwrap_or("нужен бандл свопов")
        )
    };
    let legs = r
        .legs
        .iter()
        .map(|lg| {
            let hops = lg
                .hops
                .iter()
                .map(|h| format!("{:?} {}", h.kind, h.pool))
                .collect::<Vec<_>>()
                .join(" → ");
            format!(
                "доля {}% [{hops}] выход {} (amountOutMin {})",
                (lg.share * Decimal::from(100)).round_dp(2).normalize(),
                n(lg.expected_out),
                n(lg.amount_out_min)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    format!("{title} ({:?}, {exec}): {legs}", r.mode)
}

/// Расчётная монета площадки для подписи суммы (Card.quotes, venue.quote_asset); не задана — так и сказано.
/// Ошибок нет.
fn quote(c: &Card, venue: &str) -> String {
    c.quotes
        .get(venue)
        .cloned()
        .unwrap_or_else(|| "(venue.quote_asset не задана)".into())
}

/// Что делает: текст карточки. Принимает: карточку. Возвращает: многострочный текст. Ошибок нет.
pub fn text(c: &Card) -> String {
    let mut l = Vec::new();
    let mark = if c.dry { "[СУХОЙ] " } else { "" };
    // Аудит rest_02, п. 5: сеть монеты рядом с адресом — один адрес в разных сетях — разные монеты.
    let net = match &c.chain {
        Some(ch) => format!(" (сеть {ch})"),
        None => " (сеть не определена)".into(),
    };
    l.push(format!(
        "{mark}Сигнал: {} {}{net}",
        c.ticker,
        c.contract.as_deref().unwrap_or("(контракт неизвестен)")
    ));
    l.push(format!("Купить на {} → продать на {}", c.buy_on, c.sell_on));
    l.push(format!(
        "Купить {} {} по {} (средняя), продать {} {} по {}",
        n(c.qty),
        c.buy_ticker,
        n(c.buy_avg),
        n(c.sell_qty),
        c.sell_ticker,
        n(c.sell_avg)
    ));
    for b in &c.books {
        let side = if b.side == Side::Buy { "asks" } else { "bids" };
        let body = match (&b.error, b.usd_in_band, b.band_pct) {
            (Some(e), _, _) => e.clone(),
            (None, Some(usd), Some(band)) => format!(
                "лучшая {}, в полосе ±{}% — {} {} ({} уровней{})",
                b.best.map(n).unwrap_or_default(),
                n(band),
                n(usd),
                quote(c, &b.venue),
                b.levels,
                if b.beyond {
                    "; полоса шире загруженных уровней venue.depth_levels"
                } else {
                    ""
                }
            ),
            _ => "нет данных".into(),
        };
        l.push(format!("Стакан {} ({side}): {body}", b.venue));
    }
    for p in &c.pools {
        let side = if p.side == Side::Buy {
            "покупки"
        } else {
            "продажи"
        };
        let body = match (p.depth_usd, &p.error) {
            (Some(d), _) => format!(
                "глубина {side} {} {} в полосе ±{}%{}{}",
                n(d),
                quote(c, &p.venue),
                p.band_pct.map(n).unwrap_or_default(),
                if p.deep { "" } else { " (мелкий)" },
                if p.full {
                    ""
                } else {
                    ", полоса прочитана не целиком"
                }
            ),
            (None, Some(e)) => e.clone(),
            (None, None) => "глубина не посчитана".into(),
        };
        l.push(format!(
            "Пул {} {:?} {}: {body}, блок {}",
            p.venue, p.kind, p.pool, p.block
        ));
    }
    if let Some(r) = &c.route {
        l.push(route_line("Маршрут на сделку", r));
    }
    if let Some(r) = &c.signal_route {
        l.push(route_line(
            "Лучший найденный маршрут (сигнал, на сделку НЕ идёт)",
            r,
        ));
    }
    let budget = c.budget.map(n).unwrap_or_else(|| "—".into());
    // Бюджет и прибыль — в валюте учёта (evm_profiles::LEDGER_QUOTE): круг через другую расчётную монету пересчитан
    // в неё конверсией исходной биржи (settlement_cycle).
    let lq = crate::settings::evm_profiles::LEDGER_QUOTE;
    l.push(format!(
        "Прибыль на бюджете {budget} {lq}: {} {lq} ({}%)",
        n(c.profit_usd),
        c.profit_pct.round_dp(4).normalize()
    ));
    l.push(match &c.max {
        Ok(m) => format!(
            "Без бюджета: наибольший проверенный объём {} (прибыль {}; поиск бисекцией — при нескольких участках прибыльности дальний может быть пропущен), макс. прибыль {} USDT на {}; локальная граница поиска — {}",
            m.max_qty.map(n).unwrap_or_else(|| "—".into()),
            m.max_profit.map(n).unwrap_or_else(|| "—".into()),
            n(m.opt_profit),
            n(m.opt_qty),
            m.limit
        ),
        Err(e) => format!("Без бюджета: не посчитано — {e}"),
    });
    for k in &c.links {
        let what = if k.kind == "pair" {
            "Пара"
        } else {
            "Пул"
        };
        let target = k.url.clone().or_else(|| k.why.clone()).unwrap_or_default();
        l.push(format!("{what} {} {}: {target}", k.venue, k.label));
    }
    l.join("\n")
}
