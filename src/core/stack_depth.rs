//! Файл: core/stack_depth.rs (только тесты)
//! Что делает: измеряет, сколько стека рабочего потока tokio заняла работа (решение 671). Поток получает стек TOP — в него помещается
//! всё, — работа начинает с того, что заполняет свободный стек меткой, а после неё ищется самый глубокий адрес, где метка стёрта. Одно
//! выполнение даёт число, падения процесса нет: порог подбором (tests/ride_pair_stack_680.rs) стоил бы десятка запусков на случай.
//! Глубина считается от начала потока. spot — глубина в названном месте (вход в адаптер площадки).
//!
//! Разбор кадров: ARB_DEPTH_STACK=<байт> — поток со стеком этого размера без метки: переполнение ловит отладчик.
//! on_worker — тест на рабочем потоке с известным стеком (WORKER).
//! Кто вызывает: core/{sale_depth, closed_flow, closed_repeat, closed_stack, sale_reverted}_tests.rs; tests/private_stack_670.rs включает
//! этот файл как свой модуль. От чего зависит: tokio. Настроек нет.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;

/// Стек рабочего потока на время замера.
const TOP: usize = 16 * 1024 * 1024;
/// Нижний край стека не трогаем: там защитная страница.
const EDGE: usize = 256 * 1024;
/// Сколько ниже текущего кадра оставить самим функциям заполнения.
const OWN: usize = 16 * 1024;
const MARK: u64 = 0xA5C3_96E1_5A3C_691E;

/// Стек рабочего потока в тестах продаж. В сборке бота — 2 МиБ, вдвое меньше настоящего (runtime.rs WORKER_STACK). Без оптимизации та же
/// продажа в 4–6 раз глубже: наибольшее 25.12 — 2,8 МиБ против 0,54 (прогон 51813622654), до правок было 6,6 (51809284458).
pub const WORKER: usize = if cfg!(debug_assertions) { 16 * 1024 * 1024 } else { 2 * 1024 * 1024 };
/// Предел глубины одной продажи: наибольшее замера с запасом около 40 %. Тест упал — новый кадр на пути продажи: в кучу или в цикл
/// sell_loop.rs, а не поднимать предел.
pub const LIMIT: usize = if cfg!(debug_assertions) { 4 * 1024 * 1024 } else { 768 * 1024 };

/// Тело теста — на рабочем потоке со стеком WORKER. Паника тела — паника теста.
pub fn on_worker(body: impl Future<Output = ()> + Send + 'static) {
    let mut rt = tokio::runtime::Builder::new_multi_thread();
    let rt = rt.worker_threads(1).thread_stack_size(WORKER).enable_all().build().unwrap();
    rt.block_on(async move { tokio::spawn(body).await.unwrap() });
}

/// Названные места и глубина в них.
pub type Spots = BTreeMap<&'static str, usize>;

thread_local! {
    static BASE: Cell<usize> = const { Cell::new(0) };
    static SPOTS: RefCell<Spots> = const { RefCell::new(BTreeMap::new()) };
}

/// Адрес текущего кадра.
#[inline(never)]
fn here() -> usize {
    let x = 0u8;
    std::hint::black_box(std::ptr::addr_of!(x)) as usize
}

/// Запоминает глубину здесь под именем `name` (наибольшую). Вне замера — ничего.
pub fn spot(name: &'static str) {
    let base = BASE.get();
    if base != 0 {
        let depth = base.saturating_sub(here());
        SPOTS.with_borrow_mut(|s| {
            let x = s.entry(name).or_default();
            *x = (*x).max(depth);
        });
    }
}

/// Свободный стек потока: от нижнего края до кадров заполнения.
fn free(base: usize) -> std::ops::Range<usize> {
    let align = |x: usize| x & !7;
    align(base - (TOP - EDGE))..align(here() - OWN)
}

#[inline(never)]
fn paint(base: usize) {
    for at in free(base).step_by(8) {
        // SAFETY: адреса — в стеке этого же потока (TOP байт от base), ниже всех живых кадров с запасом OWN и выше защитной страницы.
        unsafe { std::ptr::write_volatile(at as *mut u64, MARK) };
    }
}

/// Самый глубокий стёртый адрес.
#[inline(never)]
fn lowest(base: usize) -> usize {
    // SAFETY: как в paint; память заполнена меткой этим же потоком.
    free(base).step_by(8).find(|at| unsafe { std::ptr::read_volatile(*at as *const u64) } != MARK).unwrap_or(base)
}

/// Выполняет работу на рабочем потоке. Возвращает: глубину в байтах и названные места. Паника работы — паника здесь.
pub fn measure<W: Future<Output = ()> + Send + 'static>(work: impl FnOnce() -> W + Send + 'static) -> (usize, Spots) {
    let small = std::env::var("ARB_DEPTH_STACK").ok().and_then(|s| s.parse::<usize>().ok());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_stack_size(small.unwrap_or(TOP))
        .on_thread_start(|| BASE.set(here()))
        .enable_all()
        .build()
        .unwrap();
    let job = async move {
        let (thread, base) = (std::thread::current().id(), BASE.get());
        if small.is_none() {
            paint(base);
        }
        SPOTS.take();
        Box::pin(work()).await;
        assert_eq!(std::thread::current().id(), thread, "работа ушла на другой поток");
        (if small.is_none() { base - lowest(base) } else { 0 }, SPOTS.take())
    };
    rt.block_on(async move { tokio::spawn(job).await.unwrap() })
}
