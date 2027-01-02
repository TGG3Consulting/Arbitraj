//! Файл: gateway/sell_probe.rs
//! Что делает: решение 526 — факт пробы продажи выхода через исполнитель DEX (SellProbe): откатилась ли проба по
//! minOut, реальный выход R той же продажи с minOut 1 ед. (если замер прошёл), выход модели X (сумма долей), единица
//! (расчётная монета площадки), блок и время блока замера. Единственный владелец записи — адаптер DEX
//! (venues/bsc_dex/exec/executor/remeasure.rs): факт дописывается в текст ошибки продажи меткой «[проба 526: …]».
//! Почему в тексте, а не полем GatewayError: текст ошибки продажи — тот путь, который уже гарантированно доходит
//! от адаптера до алерта (StuckAlert.error — core/sell_unsent.rs, core/manual_sell.rs; факт журнала BILL 14.12: текст
//! «доля 1: minOut …» из адаптера дошёл до алерта и хронологии), без правки сотен конструкций ошибки шлюза и без
//! гонки канала событий. Ядро и уведомления читают факт разбором метки (parse) — только своей метки, не текста узла.
//! Здесь же — текст узла при откате require(received >= minOut, "minOut") (факт журнала PIG 09.11) и точная проверка
//! этого текста для старых записей без метки (вместо подстроки «minOut», которая есть в любом тексте долей).
//! Решение 770: продажа по показанной человеку цене (Remeasure.least) остановлена границей — рядом ещё одна метка, Bound: сама граница, по которой отказали (её пишут и исполнитель, и Universal Router).
//! Без такой цены её нет, и тексты прежние.
//! Кто вызывает: venues/bsc_dex/exec/executor/remeasure.rs (пишет), notify/human.rs (min_out_failed), notify/reason.rs
//! (strip — метка не показывается в Telegram),
//! core/manual_relay.rs (оценка «здесь»).
//! От чего зависит: rust_decimal, gateway/errors.rs.
//! Настройки: нет.

use std::borrow::Cow;
use std::str::FromStr;

use rust_decimal::Decimal;

use super::errors::GatewayError;

/// Текст узла при откате require(received >= minOut, "minOut") исполнителя со строками (v3/v4; факт журнала PIG 09.11).
pub const NODE_MIN_OUT_TEXT: &str = "execution reverted: minOut";
/// Начало машинной метки факта в тексте ошибки.
const MARK: &str = "[проба 526:";

/// Начало метки границы (Bound).
const BOUND: &str = "[граница 770:";

/// Решение 770: граница выхода пере-замера, которая оказалась ниже цены, показанной человеку: меньшее из пробы и выхода при налоге сети.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    pub bound: Decimal,
    /// Выход модели на то же количество.
    pub model: Decimal,
    /// Валюта, за которую продавали.
    pub unit: String,
}

impl Bound {
    /// Метка для текста ошибки. Ошибок нет.
    pub fn text(&self) -> String {
        format!("{BOUND} bound={} model={} unit={}]", self.bound.normalize(), self.model.normalize(), self.unit.replace(char::is_whitespace, "_"))
    }

    /// Последняя метка текста. None — её нет или она не разбирается. Ошибок нет.
    pub fn parse(text: &str) -> Option<Bound> {
        let body = text.rsplit_once(BOUND)?.1.split_once(']')?.0;
        let get = |k: &str| body.split_whitespace().find_map(|t| t.strip_prefix(k)?.strip_prefix('='));
        Some(Bound { bound: get("bound")?.parse().ok()?, model: get("model")?.parse().ok()?, unit: get("unit")?.to_string() })
    }

    /// Какую долю выхода модели дала граница. None — модели нет. Ошибок нет.
    pub fn share(&self) -> Option<Decimal> {
        self.bound.checked_div(self.model)
    }
}

/// Факт пробы продажи выхода (решение 526).
#[derive(Debug, Clone, PartialEq)]
pub struct SellProbe {
    /// Откат первой пробы — по minOut: текст узла или пустой откат, а та же проба с minOut 1 ед. прошла и R < minOut.
    pub min_out: bool,
    /// Реальный выход той же продажи с minOut 1 ед. (None — замер не прошёл).
    pub real_out: Option<Decimal>,
    /// Выход модели — сумма ожидаемых долей.
    pub model: Decimal,
    /// Единица R и X — расчётная монета площадки (place_label::quote).
    pub unit: String,
    /// Номер блока замера.
    pub block: u64,
    /// Время блока замера, с (unix).
    pub ts: u64,
}

impl SellProbe {
    /// Текст для ошибки (хронология, журнал, алерт): человеческая часть и машинная метка. Принимает: по долям
    /// ожидаемый выход. Возвращает: строку. Ошибок нет.
    pub fn text(&self, legs: &[Decimal]) -> String {
        let r6 = |d: Decimal| d.round_dp(6).normalize().to_string();
        let parts: Vec<String> = legs.iter().map(|e| r6(*e)).collect();
        let real = self.real_out.map_or("-".to_string(), r6);
        let human = match self.real_out {
            Some(r) => format!(
                "реальный выход пробы {} {u} при модели {} {u} (доли модели: {})",
                r6(r),
                r6(self.model),
                parts.join(" + "),
                u = self.unit
            ),
            None => format!(
                "реальный выход пробы не получен, модель {} {u} (доли модели: {})",
                r6(self.model),
                parts.join(" + "),
                u = self.unit
            ),
        };
        format!(
            "{human}; откат по minOut — {} {MARK} min_out={} real={real} model={} unit={} block={} ts={}]",
            if self.min_out { "да" } else { "нет" },
            u8::from(self.min_out),
            r6(self.model),
            self.unit.replace(char::is_whitespace, "_"),
            self.block,
            self.ts
        )
    }

    /// Разбор метки из текста ошибки (последняя метка — последняя проба). Принимает: текст. Возвращает: None — метки
    /// нет или она не разбирается. Ошибок нет.
    pub fn parse(text: &str) -> Option<SellProbe> {
        let start = text.rfind(MARK)? + MARK.len();
        let body = &text[start..];
        let body = &body[..body.find(']')?];
        let get = |k: &str| {
            body.split_whitespace()
                .find_map(|t| t.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
        };
        let real = match get("real")? {
            "-" => None,
            v => Some(Decimal::from_str(v).ok()?),
        };
        Some(SellProbe {
            min_out: get("min_out")? == "1",
            real_out: real,
            model: Decimal::from_str(get("model")?).ok()?,
            unit: get("unit")?.to_string(),
            block: get("block")?.parse().ok()?,
            ts: get("ts")?.parse().ok()?,
        })
    }
}

/// Текст без машинных меток «[проба 526: …]» и «[граница 770: …]» (для показа человеку: Telegram, экран; человеческая строка «реальный
/// выход пробы R при модели X» остаётся). Принимает: текст. Возвращает: текст. Ошибок нет.
pub fn strip(text: &str) -> String {
    plain(&without(text, MARK))
}

/// Текст без метки «[граница 770: …]»: её читает только ядро. Ошибок нет.
pub fn plain(text: &str) -> String {
    without(text, BOUND)
}

/// Та же ошибка без метки границы — для журнала и уведомлений; метки нет — она сама, без копии. Ошибок нет.
pub fn unmarked(e: &GatewayError) -> Cow<'_, GatewayError> {
    if e.message.contains(BOUND) { Cow::Owned(GatewayError { message: plain(&e.message), ..e.clone() }) } else { Cow::Borrowed(e) }
}

/// То же об одной метке. Ошибок нет.
fn without(text: &str, mark: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(mark) {
        out.push_str(rest[..i].trim_end());
        match rest[i..].find(']') {
            Some(j) => rest = &rest[i + j + 1..],
            None => rest = "",
        }
    }
    out.push_str(rest);
    out
}

/// Есть ли в тексте ровно текст узла NODE_MIN_OUT_TEXT (после него — конец или не буква/цифра): «доля k: minOut …» и
/// «execution reverted: minOutX» — нет. Принимает: текст. Ошибок нет.
pub fn has_node_min_out(text: &str) -> bool {
    text.match_indices(NODE_MIN_OUT_TEXT).any(|(i, m)| {
        text[i + m.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

/// Откатилась ли продажа по minOut: по факту пробы (метка), а у записи без метки (до решения 526) — по точному тексту
/// узла. Принимает: текст отказа. Ошибок нет.
pub fn min_out_failed(text: &str) -> bool {
    match SellProbe::parse(text) {
        Some(p) => p.min_out,
        None => has_node_min_out(text),
    }
}
