//! Файл: tests/return_again_681.rs
//! Что делает: проверка механизма, не запись — решение 681 на живом ядре (стенд tests/deod_661_common: цены площадок задаёт
//! тест, адреса депозита у цели нет, поэтому вывод не запрашивается никогда). «Перегон» не отправлен — выход один раз
//! выбирается заново: по новым ценам продан здесь, при прежних — второй срыв ведёт прежним путём, третьего выбора нет.
//! Проверено только тестами.
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck, relay, return_again), tests/deod_661_common.
//! Сделка, счёт и монета у тестов файла одни, а карта перегонов и замок счёта — общие на процесс: тесты идут по одному (alone).
mod deod_661_common;

use std::sync::Mutex;

use arb::core::deal::Step;
use deod_661_common::*;

static ONE: Mutex<()> = Mutex::new(());

/// Тело теста на большом стеке, по одному в процессе.
fn alone<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let _turn = ONE.lock().unwrap_or_else(|p| p.into_inner());
    big(body);
}

/// Сколько строк хронологии содержат текст.
fn count(t: &[String], what: &str) -> usize {
    t.iter().filter(|l| l.contains(what)).count()
}

/// Цены прежние: два перегона, один повторный выбор, вывода нет, дальше — порог убытка и человек.
#[test]
fn second_failure_goes_the_old_way() {
    alone(async {
        let s = both("681-twice", "0.000126", "0.0084").await;
        s.settled().await;
        let t = run(&s, tail()).await;
        waits(&s, &t);
        assert_eq!(t.iter().filter(|l| l.starts_with("Перегон на") && !l.contains("не отправлен")).count(), 2, "{t:#?}");
        assert_eq!(count(&t, "Один раз выбираем выход заново"), 1, "{t:#?}");
        assert_eq!(count(&t, "вывод не повторяем"), 1, "{t:#?}");
        assert_eq!(*s.bingx.0.withdrawals.lock().unwrap(), 0);
        let x = s.saved(REST);
        assert_eq!((x.relays, x.transit_to.clone(), x.qty), (0, None, d(LEFT)), "{t:#?}");
        let alerts = s.core.inner.alerts.lock().unwrap();
        assert!(alerts.values().all(|(_, d)| !d.reselected), "кнопка получает сделку без отметки");
    });
}

/// Пока перегон срывался, цена здесь стала лучше цели: второй выбор продаёт здесь, а не едет.
#[test]
fn second_choice_uses_fresh_prices() {
    alone(async {
        let s = both("681-fresh", "0.000126", "0.0084").await;
        s.settled().await;
        s.bingx.0.after_quote.lock().unwrap().push_back(level("0.0122", "500000"));
        let t = run(&s, tail()).await;
        assert_eq!(count(&t, "Один раз выбираем выход заново"), 1, "{t:#?}");
        assert_eq!(s.orders().len(), 1, "{t:#?}");
        assert_eq!((s.saved(REST).step, *s.bingx.0.withdrawals.lock().unwrap()), (Step::Closed, 0), "{t:#?}");
    });
}
