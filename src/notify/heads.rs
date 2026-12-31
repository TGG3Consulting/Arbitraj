//! Файл: notify/heads.rs
//! Что делает: первая строка сообщения Telegram для каждого события каталога (решение 164) — значок уровня и что
//! случилось, по-русски, без внутренних слов и номеров решений. Описание события для экрана «Уведомления» остаётся
//! в notify/catalog.rs (title); здесь — только то, что видит человек в телефоне. Если текст события уже начинается
//! со значка (собран notify/human.rs Msg), заголовок отсюда не добавляется.
//! Кто вызывает: notify/dispatch.rs; low_gas_text — core/gas_ticker.rs (уведомление risk.low_bnb).
//! От чего зависит: notify/human.rs (значки, Msg), notify/reason.rs (tidy — для low_gas_text).
//! Настройки: нет.

use super::human::{GREEN, INFO, OK, RED, STOP, WARN};

/// Заголовок события. Принимает: код события. Возвращает: «значок заголовок»; нет в списке — ℹ️ и название из каталога.
pub fn head(code: &str, title: &str) -> String {
    match find(code) {
        Some((icon, h)) => format!("{icon} {h}"),
        None => format!("{INFO} {title}"),
    }
}

/// Что делает: текст события risk.low_bnb (ключ прежний) с заголовком по тикеру газа площадки — «⚠️ Мало <тикер> на
/// газ» (аудит 28.11.2026: у BSC — прежний «Мало BNB на газ», у Base/Ethereum — «Мало ETH на газ»). Строки — как у
/// dispatch::body (тот же шаблон Msg); текст уже со своим заголовком — как есть. Принимает: тикер газа (dex.gas_ticker
/// площадки), текст причины. Возвращает: текст со своим заголовком (dispatch::body отдаёт его как есть). Ошибок нет.
pub fn low_gas_text(gas: &str, text: &str) -> String {
    if super::human::has_head(text) {
        return text.to_string();
    }
    let (id, rest) = super::human::split_deal(text);
    let mut m = super::human::Msg::new(WARN, format!("Мало {gas} на газ"));
    for l in super::reason::tidy(rest).lines() {
        m = m.line(l);
    }
    m.id(id.unwrap_or_default()).render()
}

/// Значок и заголовок события. Возвращает: None — события нет в списке.
#[rustfmt::skip]
fn find(code: &str) -> Option<(&'static str, &'static str)> {
    Some(match code {
        "deal.candidate" => (INFO, "Найдена выгодная сделка"),
        "episode.opened" => (INFO, "Появилась арбитражная ситуация"),
        "episode.closed" => (INFO, "Арбитражная ситуация закончилась"),
        "window.opened" => (INFO, "Запись окна началась"),
        "window.closed" => (INFO, "Запись окна закончена"),
        "window.stopped" => (WARN, "Запись окна остановлена: кончилось место"),
        "deal.replanned" => (INFO, "План покупки пересчитан: цена ушла"),
        "deal.buy_filled" => (OK, "Куплено"),
        "deal.transfer_sent" => (INFO, "Перевод отправлен"),
        "deal.transfer_credited" => (OK, "Перевод зачислен"),
        "deal.credit_hold" => (WARN, "Биржа зачислила меньше записи депозита"),
        "deal.no_fact" => (WARN, "Баланс биржи не читается — сделка ждёт"),
        "deal.credit_visible" => (OK, "Сделка возвращена в работу: депозит появился"),
        "deal.no_snapshot_locked" => (WARN, "Снимок посторонних не пишется: locked на счёте"),
        "deal.sale_unknown_block" => (STOP, "Монета заблокирована: исход продажи неизвестен"),
        "deal.partial_waits_review" => (WARN, "Сделка ждёт разбора другой сделки"),
        "transfer.to_trading_failed" => (WARN, "Зачислено, но не переведено на торговый счёт"),
        "deal.sell_filled" => (OK, "Продано"),
        "deal.dust" => (INFO, "После продажи остался остаток монеты"),
        "deal.closed" => (OK, "Сделка закрыта"),
        "cycle.dry" => (INFO, "Сухая проверка цикла DEX ↔ DEX"),
        "exec.verified" => (INFO, "Маршрут DEX проверен перед сделкой"),
        "exec.order_not_filled" => (WARN, "Ордер не исполнился"),
        "exec.swap_reverted" => (STOP, "Обмен на DEX откатился"),
        "exec.withdraw_rejected" => (STOP, "Биржа отклонила вывод"),
        "exec.withdraw_fail_pending" => (WARN, "Вывод завис в сети — ждём подтверждения биржи"),
        "exec.transfer_slow" => (WARN, "Перевод идёт дольше нормы"),
        "exec.deposit_not_credited" => (STOP, "Депозит не зачислен"),
        "exec.credit_mismatch" => (WARN, "Монеты пришли, а биржа не подтверждает депозит"),
        "exec.chain_cross_ok" => (OK, "Перепутанные выводы сошлись"),
        "exec.chain_hash_mismatch" => (WARN, "Перевод пришёл, но биржа-отправитель показывает другое"),
        "exec.verify_rejected" => (WARN, "Сделка DEX отменена перед отправкой: цена уехала"),
        "balance.external" => (WARN, "Баланс изменился не ботом"),
        "risk.stop" => (STOP, "Торговля остановлена"),
        "core.sieve_violation" => (WARN, "Отсев по границе ошибся: расчёт принял отсечённого"),
        "risk.daily_loss" => (STOP, "Торговля остановлена: дневной лимит убытка"),
        "risk.venue_daily_loss" => (STOP, "Направление на паузе: дневной лимит убытка"),
        "risk.daily_limit_reset" => (INFO, "Лимит дня сброшен"),
        "risk.reconcile_mismatch" => (WARN, "Балансы не сходятся с учётом бота"),
        "risk.reconcile_paused" => (WARN, "Пауза от сверки балансов"),
        "risk.reconcile_resumed" => (OK, "Балансы сошлись — пауза от сверки снята"),
        "risk.auto_resumed" => (OK, "Пауза снята сама — причина ушла"),
        // Аудит 28.11.2026: заголовок с тикером газа площадки собирает low_gas_text (BNB у BSC, ETH у Base/Ethereum);
        // этот — только когда тикер не прочитан (dex.gas_ticker не задана).
        "risk.low_bnb" => (WARN, "Мало монеты газа"),
        "risk.low_usdt" => (WARN, "Мало USDT для покупок"),
        "net.currency_unset" => (STOP, "Не задана валюта сети — сеть не торгует"),
        "quotes.k_missing" => (WARN, "Нет коэффициента валюты биржи"),
        "venue.disconnected" => (WARN, "Связь с площадкой потеряна"),
        "venue.reconnected" => (OK, "Связь с площадкой восстановлена"),
        "venue.rate_limited" => (WARN, "Слишком частые запросы к площадке"),
        "venue.waf_blocked" => (STOP, "WAF биржи блокирует запросы — пауза"),
        "venue.waf_cleared" => (OK, "Блок WAF биржи снят"),
        "dex.receipts_stuck" => (WARN, "Данные блоков BSC отстают — пулы перечитаны"),
        "dex.node_stalled" => (STOP, "Узел BSC: блок не растёт"),
        "dex.balancer_unpaused" => (WARN, "Balancer V3: паузу сняли — торговля начнётся сама"),
        "dex.hanji_book_failed" => (WARN, "Книга Hanji не опубликована"),
        "dex.node_resumed" => (OK, "Узел BSC: блоки снова идут"),
        "dex.pool_unread" => (WARN, "Пул DEX не читается"),
        "dex.implementation_changed" => (STOP, "Реализация DEX сменилась — площадка закрыта"),
        "dex.graph_stale" => (WARN, "Граф маршрутов DEX отстал — котировки по классике"),
        "dex.graph_mismatch" => (WARN, "Граф маршрутов DEX: самопроверка нашла расхождение — снимок заменён"),
        "dex.graph_owner_failed" => (WARN, "Фоновая задача графа маршрутов DEX перезапущена"),
        "venue.feed_conn_blocked" => (WARN, "Стаканы биржи молчат, но идёт сделка — соединение не трогаю"),
        "venue.feed_conn_giveup" => (STOP, "Соединение стаканов биржи не оживает — нужен человек"),
        "venue.transfer_status" => (INFO, "Изменился ввод или вывод монеты"),
        "venue.deposit_address_changed" => (WARN, "Адрес депозита биржи изменился"),
        "venue.delisting" => (WARN, "Монета в делистинге на бирже"),
        "route.quarantine_in" => (WARN, "Направление на паузе (карантин)"),
        "route.quarantine_out" => (OK, "Направление снова торгуется"),
        "coin.check_done" => (INFO, "Проверка монет закончена"),
        "coin.blacklisted" => (WARN, "Монета в чёрном списке"),
        "coin.credit_shortfall" => (WARN, "Пришло меньше монет, чем ожидали — монета в чёрном списке"),
        "coin.ticker_unit" => (WARN, "Единица тикера биржи не подтверждена — цены расходятся на порядок, сделки нет"),
        "coin.sell_slip" => (WARN, "Продажи хуже плана подряд — монета в чёрном списке"),
        "coin.presell_cut" => (WARN, "Монеты в симуляции не нарисованы — объём урезан до чужих балансов"),
        "coin.exit_gap" => (WARN, "Реальный выход продажи ниже модели — монета закрыта для входа"),
        "venue.account_problem" => (WARN, "Проблема в аккаунте биржи — исправьте"),
        "venue.withdraw_limit" => (STOP, "Лимит вывода биржи исчерпан — биржа на паузе"),
        "coin.withdraw_refused" => (WARN, "Вывод монеты с биржи отклонён — входы с неё закрыты"),
        "deal.sell_market_range" => (WARN, "Биржа отклонила ордер по цене — отправлен рыночный ордер"),
        "coin.unblacklisted" => (OK, "Монета убрана из чёрного списка"),
        "dex.check_not_configured" => (WARN, "Проверка налогов DEX не настроена"),
        "pool.hook_excluded" => (INFO, "Пул исключён"),
        "pool.quoter_paused" => (STOP, "Пул DEX на паузе: расчёт разошёлся с квотером"),
        "pool.quoter_resumed" => (OK, "Пауза пула DEX снята: сверка с квотером прошла"),
        "stuck.detected" => (WARN, "Монета застряла: продавать сейчас невыгодно"),
        "stuck.loss_alert" => (STOP, "Нужно решение: убыток выше порога"),
        "stuck.relayed" => (INFO, "Монета перегнана на другую площадку"),
        "stuck.market_sold" => (WARN, "Застрявшая монета продаётся по рынку"),
        "manual.record" => (WARN, "Ручное управление: нужно действие"),
        "manual.wait_lost" => (WARN, "Ожидание ручной кнопки потеряно при перезапуске"),
        "manual.taken" => (INFO, "Монеты взяты на себя"),
        "manual.returned" => (OK, "Монеты возвращены боту"),
        "balance.sell" => (INFO, "Продажа из панели «Балансы»"),
        "send.channel_rejected" => (WARN, "Канал отправки не принял транзакцию"),
        "send.tx_not_included" => (WARN, "Транзакция не попала в блок"),
        "send.tx_reverted" => (STOP, "Транзакция откатилась — газ потрачен"),
        "send.private_reverted" => (STOP, "Строитель Ethereum выключен: включил откат"),
        "send.no_builder" => (STOP, "Нет строителя блоков Ethereum: круги стоят"),
        "send.sell_no_builder" => (RED, "Продажа ждёт строителя блоков Ethereum"),
        "send.sell_missed" => (WARN, "Продажа не входит в блок — бот продолжает"),
        "send.sell_tip_unset" => (WARN, "Чаевые продажи в Ethereum не заданы"),
        "send.private_late_buy" => (RED, "Закрытая транзакция вошла после закрытия сделки — проверьте монеты"),
        "send.private_miss_pause" => (WARN, "Покупки монеты на паузе: не входят в блок"),
        "send.outcome_unknown" => (STOP, "Итог операции неизвестен — нужна проверка"),
        "outcome.resolved" => (OK, "Исход операции выяснен ботом"),
        "outcome.unresolved" => (STOP, "Исход операции бот не выяснил — нужна проверка"),
        "send.queue_halted" => (RED, "Кошелёк DEX остановлен до проверки"),
        "wallet.persist_failed" => (STOP, "Не записывается состояние кошелька"),
        "wallet.persist_ok" => (OK, "Состояние кошелька снова записывается"),
        "venue.money_event_delayed" => (WARN, "Бот узнал о событии по деньгам с задержкой"),
        "dex.swap_waits_inflow" => (WARN, "Обмен на DEX ждёт поступления в кошелёк"),
        "dex.rfq_skipped" => (WARN, "Источник RFQ DEX не участвует в котировке"),
        "dex.oracle_stale" => (WARN, "Цена оракула пула DEX устарела / снова свежая"),
        "dex.rebuilt_after_approve" => (INFO, "Обмен на DEX пересобран после разрешения"),
        "send.tip_share_max" => (WARN, "Доля чаевых DEX дошла до максимума"),
        "send.queue_released" => (GREEN, "Кошелёк DEX снова работает"),
        "send.queue_alert" => (RED, "Очередь кошелька занята"),
        "gas.buy_needed" => (RED, "Нет газа на кошельке"),
        "gas.funded" => (GREEN, "Газ пришёл"),
        "deal.restart_summary" => (RED, "Сделки после перезапуска"),
        "send.tip_blocked" => (WARN, "Чаевые канала заблокированы"),
        "send.tip_unblocked" => (OK, "Чаевые канала снова платятся"),
        "manual.gas_reask" => (RED, "Продажа не входит — продать по цене сейчас?"),
        "executor.deployed" => (INFO, "Развёртывание исполнителя"),
        "borrower.deployed" => (INFO, "Развёртывание заёмщика FlashCycle"),
        "module.deployed" => (INFO, "Размещение модуля рынка"),
        "bundle.assembled" => (INFO, "Бандл DEX собран"),
        "bundle.simulated" => (OK, "Бандл DEX прошёл проверку"),
        "bundle.sim_reverted" => (WARN, "Бандл DEX не прошёл проверку — не отправлен"),
        "bundle.sent" => (INFO, "Бандл DEX отправлен"),
        "bundle.included" => (OK, "Бандл DEX в блоке"),
        "bundle.not_included" => (WARN, "Бандл DEX не попал в блок — газ не потрачен"),
        "usdt.relayed" => (OK, "USDT перегнаны"),
        "usdt.relay_failed" => (STOP, "Перегон USDT не состоялся"),
        "fund.step_unknown" => (STOP, "Деньги сделки: итог перевода неизвестен"),
        "usdt.not_returned" => (WARN, "Выручка не вернулась на площадку покупки"),
        "usdt.swap_waits" => (WARN, "Обмен выручки ждёт вас"),
        "usdt.return_waits" => (WARN, "Возврат выручки ждёт вас"),
        "wallet.added" => (INFO, "Кошелёк DEX добавлен"),
        "wallet.mapping_changed" => (INFO, "Привязка кошельков изменена"),
        "wallet.executor_deployed" => (OK, "Исполнитель кошелька развёрнут"),
        "wallet.executor_v1" => (WARN, "Исполнитель кошелька v1 — BNB через форки не торгуется"),
        "core.calc_stalled" => (RED, "Расчёты встали"),
        "core.calc_resumed" => (GREEN, "Расчёты снова идут"),
        "system.started" => (OK, "Бот запущен"),
        "system.stopped" => (STOP, "Бот остановлен"),
        "system.secrets_unlocked" => (OK, "Секреты разблокированы"),
        "system.ledger_stuck" => (STOP, "Файл учёта не пишется"),
        "system.ledger_ok" => (OK, "Файл учёта снова пишется"),
        "system.settings_changed" => (INFO, "Изменены настройки"),
        _ => return None,
    })
}

/// Есть ли заголовок у каждого события каталога (для теста полноты). Возвращает: коды без заголовка.
pub fn missing() -> Vec<&'static str> {
    super::catalog::EVENTS
        .iter()
        .filter(|e| find(e.code).is_none())
        .map(|e| e.code)
        .collect()
}
