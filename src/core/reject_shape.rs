//! Файл: core/reject_shape.rs
//! Что делает: решение 155 — «вид причины» для журнала повторов (reject_log.rs): текст без чисел. Числа прибыли и объёма
//! меняются на каждом расчёте, поэтому в сравнение «та же причина или нет» не входят (как в решении 139: причину
//! сравнивают по виду, а не по числам).
//! Решение 562 (Р17): `changed` — журнал кругов ожидания (зачисление депозита, статус вывода, выяснение исхода): отказ
//! паузы после 429 (код RateLimited, в тексте отсчёт миллисекунд) сравнивается по виду без чисел — одна строка на серию;
//! остальные ошибки — по точному тексту, как раньше (число бывает самой причиной: статус 7 → 8, HTTP 404 → 410).
//! Кто вызывает: core/candidates.rs, executor.rs, sieve_log.rs, window_run.rs, cycle_scan_log.rs (shape);
//! transfer_credit.rs, transfers.rs, outcome_resolve.rs (changed; круга Base settlement_credit_wait.rs в линии 1218 нет); тесты.
//! От чего зависит: ничего.
//! Настройки: нет.

/// Вид причины: каждое число (цифры с «.»/«,» внутри и знаком «-», «−», «+» перед ними) заменено на «#».
/// «прибыль −0.5184 ниже порога 0.1» → «прибыль # ниже порога #». Принимает: текст. Ошибок нет.
pub fn shape(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < c.len() {
        let sign = matches!(c[i], '-' | '−' | '+')
            && c.get(i + 1).is_some_and(char::is_ascii_digit)
            && (i == 0 || !c[i - 1].is_alphanumeric());
        if c[i].is_ascii_digit() || sign {
            i += 1;
            while i < c.len()
                && (c[i].is_ascii_digit()
                    || (matches!(c[i], '.' | ',')
                        && c.get(i + 1).is_some_and(char::is_ascii_digit)))
            {
                i += 1;
            }
            out.push('#');
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// Решение 562 (Р17): сменилась ли причина для журнала круга ожидания. by_shape = true — сравнение по виду без чисел
/// (отказ паузы после 429: в тексте отсчёт миллисекунд), иначе — по точному тексту. Запоминает то, с чем сравнивал
/// (у вида — с пометкой, чтобы смена «пауза ↔ другая ошибка» всегда давала строку).
/// Принимает: прошлый ключ (обновляется), новый текст, способ. Возвращает: true — причина другая (писать в журнал).
/// Ошибок нет.
pub fn changed(last: &mut String, text: &str, by_shape: bool) -> bool {
    let key = if by_shape {
        format!("\u{0}{}", shape(text))
    } else {
        text.to_string()
    };
    if *last == key {
        return false;
    }
    *last = key;
    true
}
