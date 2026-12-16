//! Файл: tests/core_ticker_unit_561.rs
//! Что делает: сторож решения 561 по исходникам (правка критика П5): проверка единицы тикера стоит на КАЖДОМ пути цены
//! сигнала — prices.rs: оболочка compare вызывает compare_raw и затем ticker_unit_check::check; compare_raw вызывается
//! только из compare; for_books и for_direction зовут compare. Предел «одна сделка в пути» (В2) стоит в coin_ride.rs
//! (admit и blocks_new). Число владельца применяется в settlement_unit.rs через pick (route и ранний путь ratio).
//! Новый путь цены мимо оболочки или снятая проверка этот тест не пройдёт.
//! Механизм на записанных данных — src/core/ticker_unit_tests.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: только исходники src/ (чтение файлов). Моков нет.

/// Что делает: текст файла исходников. Принимает: путь от src/. Возвращает: текст. Ошибки: паника с причиной.
fn src(rel: &str) -> String {
    let p = format!("{}/src/{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("не читается {p}: {e}"))
}

/// Что делает: тело функции по началу её объявления (до следующего «\n}\n»). Ошибки: паника — функции нет.
fn body<'a>(text: &'a str, head: &str) -> &'a str {
    let at = text.find(head).unwrap_or_else(|| panic!("нет «{head}»"));
    let rest = &text[at..];
    let end = rest.find("\n}\n").unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn every_signal_price_passes_the_unit_check() {
    let prices = src("core/prices.rs");
    let wrapper = body(&prices, "async fn compare(");
    assert!(wrapper.contains("compare_raw("), "compare должна звать compare_raw");
    assert!(
        wrapper.contains("ticker_unit_check::check("),
        "compare должна проверять единицу тикера (решение 561)"
    );
    // compare_raw — только объявление и вызов из оболочки.
    assert_eq!(prices.matches("compare_raw(").count(), 2, "compare_raw зовётся мимо compare");
    for f in ["pub async fn for_direction(", "pub(super) async fn for_books("] {
        let b = body(&prices, f);
        assert!(b.contains("compare(core"), "{f}: цена сигнала — через compare");
    }
}

#[test]
fn one_in_transit_and_owner_number_are_wired() {
    let ride = src("core/coin_ride.rs");
    assert!(body(&ride, "pub fn admit(").contains("ticker_unit::one_in_transit("));
    assert!(body(&ride, "pub fn blocks_new(").contains("ticker_unit::one_in_transit("));
    let unit = src("core/settlement_unit.rs");
    assert!(body(&unit, "fn route(").contains("ticker_units::of("));
    assert!(body(&unit, "pub fn ratio(").contains("pick("));
    assert!(body(&unit, "\nfn leg(").contains("pick("));
}
