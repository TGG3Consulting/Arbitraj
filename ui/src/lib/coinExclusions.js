/**
 * Файл: ui/src/lib/coinExclusions.js
 * Что делает: причины отсева монеты и её пар на площадке словами (core/registry.rs Exclusion, Presence). Вынесено из coinLabels.js
 * решением 770 без изменений текстов: без состояния экрана — проверяется node --test.
 * Кто вызывает: coinLabels.js (отдаёт дальше CoinRow.svelte), ui/tests/multicurCoins.test.js. От чего зависит: ни от чего.
 */

const EXCLUSION = {
  NoBscNetwork: 'нет сети BSC',
  NoContract: 'сеть BSC есть, адреса контракта нет',
  NoSpotBook: 'нет стакана: пары нет на споте или стакан ещё не пришёл',
  NoApiTrading: 'пара не торгуется через API (apiStateBuy/Sell)',
  NoUsdtAddress: 'неизвестен адрес USDT в BSC',
  NoUsdtPool: 'нет пула с USDT',
  PoolsLoading: 'пулы найдены и проверены, состояние ещё загружается (решение 61)',
};

/**
 * Причина отсева монеты на площадке (core/registry.rs, Exclusion). Принимает: строку или {вариант: данные}.
 * Возвращает: текст по-русски.
 */
export function exclusionText(e) {
  if (typeof e === 'string') return EXCLUSION[e] ?? e;
  if (e?.PairsStale !== undefined) return `справочнику пар не верим: ${e.PairsStale}`;
  // Решение 254: биржа не примет наш ордер на паре (LIMIT / timeInForce по справочнику пар биржи).
  if (e?.OrderTypeNotAccepted !== undefined) return `биржа не примет наш ордер на паре: ${e.OrderTypeNotAccepted}`;
  if (e?.PairNotTrading !== undefined) return `пара не торгуется (status ${e.PairNotTrading})`;
  if (e?.PoolsExcluded) return `все пулы исключены: ${e.PoolsExcluded.join('; ')}`;
  if (e?.NativeVsToken) return `нативная монета и токен обёртки — разные активы: ${e.NativeVsToken}`;
  if (e?.TickerConflict) return `у адреса на бирже несколько тикеров, выбрать нельзя: ${e.TickerConflict}`;
  // Аудит 28.11.2026: расчётный токен сети площадки DEX (dex.settlement_contract) не подтверждён биржами.
  if (e?.NoSettlementToken !== undefined) return `расчётный токен сети площадки DEX не подтверждён: ${e.NoSettlementToken}`;
  // Решение 770: пара к валюте биржи — без канала подписки или с валютой, которую убрали из списка.
  if (e?.NoChannel !== undefined) return `стакан не подписан: ${e.NoChannel}`;
  if (e?.NotInList !== undefined) return `${e.NotInList} убрана из списка валют биржи — новых сделок в ней нет`;
  if (e?.IntermediateNotConfigured) return `промежуточные монеты (решение 52) не заданы: ${e.IntermediateNotConfigured}`;
  return JSON.stringify(e);
}

/**
 * Что закрыто у монеты на площадке, где она есть (presence без причин отсева): ввод, вывод, покупка или продажа
 * через API (core/registry.rs Presence: can_receive, can_send, can_buy, can_sell). Направления с закрытой стороной
 * не считаются. Принимает: элемент presence. Возвращает: массив строк (пусто — всё открыто).
 */
export function limitsText(p) {
  const out = [];
  if (!p.can_receive) out.push('ввод закрыт');
  if (!p.can_send) out.push('вывод закрыт');
  if (p.can_buy === false) out.push('покупка через API закрыта (apiStateBuy)');
  if (p.can_sell === false) out.push('продажа через API закрыта (apiStateSell)');
  return out;
}

/** Валюта пары словами. Принимает: Cash (core/types/cash.rs: тикер; null или нет — основная). Возвращает: строку. */
const cashText = (c) => c ?? 'основная валюта';

/**
 * Решение 770: закрытые пары монеты на площадке, где она торгуется, — по каждой валюте биржи своя причина (Presence: base_off — пара к
 * основной валюте, more — к остальным). Принимает: элемент presence. Возвращает: [{cash, why: [строка]}] (одна валюта — пусто).
 */
export function closedPairs(p) {
  const out = [];
  if (p.base_off?.length) out.push({ cash: cashText(), why: p.base_off.map(exclusionText) });
  for (const m of p.more ?? []) {
    const why = m.excluded.map(exclusionText);
    if (!why.length && !m.can_buy) why.push('покупка через API закрыта');
    if (!why.length && !m.can_sell) why.push('продажа через API закрыта');
    if (why.length) out.push({ cash: cashText(m.cash), why });
  }
  return out;
}
