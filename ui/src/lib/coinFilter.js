// Файл: ui/src/lib/coinFilter.js
// Что делает: итог отбора монеты и фильтры экрана «Монеты» (Issue #33) — только по структурированным полям
//   GET /api/coins (core/coins_view.rs), без разбора русского текста:
//   directions (прошла), presence[].excluded (Exclusion из core/registry.rs), block.reason (BlockReason из
//   core/types/check.rs), taxes (CheckState), problem, presence[].can_send / can_receive (вывод / ввод),
//   presence[].can_buy / can_sell (покупка / продажа через API — у BingX apiStateBuy / apiStateSell). «Крючок» — только
//   по PoolsExcluded (исключены все пулы монеты); исключённые пулы при допущенных — в окне монеты, не в итоге.
// Кто вызывает: pages/Coins.svelte, components/CoinTable.svelte, components/CoinFilters.svelte (coinRowKey — ключ строки).
// От чего зависит: ничего (чистые функции над данными ядра).
// Настройки: нет.

/**
 * Итоги отбора: код → подпись. Порядок — порядок в списке фильтра и в строке.
 * Коды — свои у интерфейса; откуда каждый берётся — в reasons().
 */
export const RESULTS = [
  ['passed', 'прошла'],
  ['no_bsc', 'нет сети BSC'],
  ['no_contract', 'сеть BSC есть, адреса контракта нет'],
  ['pair_off', 'пара не торгуется (status)'],
  ['no_api', 'пара не торгуется через API (apiStateBuy/Sell)'],
  ['order_type', 'биржа не примет наш тип ордера'],
  ['pairs_stale', 'справочник пар устарел'],
  ['no_book', 'нет стакана'],
  ['no_usdt_pool', 'нет пула с USDT'],
  ['pools_loading', 'пулы найдены, загружаются'],
  ['hook', 'крючок'],
  ['tax', 'налог'],
  ['blacklist', 'в чёрном списке'],
  ['check_failed', 'проверка не прошла'],
  ['not_checked', 'не проверено'],
  ['problem', 'не оценить'],
  ['deposit_closed', 'ввод закрыт'],
  ['withdraw_closed', 'вывод закрыт'],
  ['other', 'нет направлений'],
];
const LABEL = Object.fromEntries(RESULTS);
/** Подпись итога. Принимает: код. Возвращает: строку. */
export const resultLabel = (k) => LABEL[k] ?? k;

/** Exclusion (строка или {вариант: данные}) → код итога. */
function exclusionCode(e) {
  if (e === 'NoBscNetwork') return 'no_bsc';
  if (e === 'NoContract') return 'no_contract';
  if (e === 'NoSpotBook') return 'no_book';
  if (e === 'NoApiTrading') return 'no_api';
  if (e?.OrderTypeNotAccepted !== undefined) return 'order_type';
  if (e?.PairNotTrading !== undefined || e?.NotInList !== undefined) return 'pair_off';
  if (e?.NoChannel !== undefined) return 'no_book';
  if (e?.PairsStale !== undefined) return 'pairs_stale';
  if (e === 'NoUsdtPool' || e === 'NoUsdtAddress' || e?.IntermediateNotConfigured !== undefined || e?.NoSettlementToken !== undefined) return 'no_usdt_pool';
  if (e === 'PoolsLoading') return 'pools_loading';
  // «Крючок» — только когда исключены ВСЕ пулы монеты (PoolsExcluded); исключённый пул при допущенных — не причина.
  if (e?.PoolsExcluded) return 'hook';
  return 'other';
}

/** BlockReason → код итога. */
function blockCode(r) {
  if (r === 'NotChecked') return 'not_checked';
  if (r?.CheckFailed) return 'check_failed';
  if (r?.TaxAboveLimit) return 'tax';
  if (r?.Manual) return 'blacklist';
  return 'other';
}

/**
 * Итог отбора монеты. Принимает: элемент GET /api/coins.
 * Возвращает: массив кодов RESULTS без повторов — ['passed'], если у монеты есть рабочие направления,
 *   иначе все найденные причины (может быть несколько; ничего не нашлось — ['other']).
 */
export function reasons(c) {
  if ((c.directions ?? []).length) return ['passed'];
  const out = new Set();
  for (const p of c.presence ?? []) {
    for (const e of p.excluded) out.add(exclusionCode(e));
    if (p.excluded.length) continue;
    if (!p.can_receive) out.add('deposit_closed');
    if (!p.can_send) out.add('withdraw_closed');
    // Покупка или продажа через API закрыта с одной стороны — закрыто только своё направление.
    // Решение 770: пара к основной валюте закрыта своей причиной, а годной другой нет — причина её.
    if (p.base_off?.length && !p.can_buy && !p.can_sell) for (const e of p.base_off) out.add(exclusionCode(e));
    else if (p.can_buy === false || p.can_sell === false) out.add('no_api');
  }
  if (c.block) out.add(blockCode(c.block.reason));
  if (c.taxes === 'NotChecked') out.add('not_checked');
  if (c.taxes?.Failed) out.add('check_failed');
  if (c.problem) out.add('problem');
  if (!out.size) out.add('other');
  return RESULTS.map(([k]) => k).filter((k) => out.has(k));
}

/** Состояние налогов коротко: 'known' | 'not_checked' | 'failed'. Принимает: CheckState. */
export const taxState = (t) => (t?.Known !== undefined ? 'known' : t?.OneShare !== undefined ? 'one_share' : t?.Failed ? 'failed' : 'not_checked');

/**
 * Значения для списков фильтров — только из данных. Принимает: монеты.
 * Возвращает: {venues: [id], kinds: [PoolKind]} по алфавиту.
 */
export function options(coins) {
  const venues = new Set();
  const kinds = new Set();
  for (const c of coins) {
    for (const p of c.presence ?? []) venues.add(p.venue);
    for (const p of c.pools) kinds.add(p.kind);
  }
  return { venues: [...venues].sort(), kinds: [...kinds].sort() };
}

/**
 * Подходит ли монета под фильтры. Принимает: монету и f = {text, result, venue, pools, kind, tax, onlyBlocked, unit};
 * unit (решение 561): 'unconfirmed' — у присутствия единица тикера не подтверждена, 'refused' — отказ по единице;
 * пустое значение поля — без фильтра. pools: 'yes' | 'no'; tax: 'known' | 'not_checked' | 'failed'.
 * Площадка — монета есть в справочнике этой площадки (presence), с причиной отсева или без.
 * Возвращает: bool.
 */
export function matches(c, f) {
  const q = f.text.trim().toLowerCase();
  if (q && !coinTickers(c).some((t) => t.toLowerCase().includes(q)) && !(c.asset.bsc_contract ?? '').toLowerCase().includes(q))
    return false;
  if (f.result && !reasons(c).includes(f.result)) return false;
  if (f.venue && !(c.presence ?? []).some((p) => p.venue === f.venue)) return false;
  if (f.pools === 'yes' && !c.pools.length) return false;
  if (f.pools === 'no' && c.pools.length) return false;
  if (f.kind && !c.pools.some((p) => p.kind === f.kind)) return false;
  if (f.tax && taxState(c.taxes) !== f.tax) return false;
  if (f.onlyBlocked && !c.block) return false;
  // Решение 561: единица тикера биржи — не подтверждена / есть отказ по единице (от направлений не зависит, Б4, П6).
  if (f.unit === 'unconfirmed' && !(c.presence ?? []).some((p) => p.unit_unconfirmed)) return false;
  if (f.unit === 'refused' && !(c.presence ?? []).some((p) => p.unit_refused)) return false;
  return true;
}

/**
 * Ключ строки экрана «Монеты» — как группирует ядро (core/registry_build.rs): монета с адресом в BSC — тикер + адрес;
 * без адреса — тикер + биржа (одинаковый тикер без адреса на разных биржах — разные строки: не известно, тот же ли
 * это токен). Решение 115: с двумя биржами ключ «тикер|null» повторялся (1067 строк, BingX и MEXC) — Svelte падал
 * с each_key_duplicate, экран «Монеты» не открывался.
 * Принимает: монету из GET /api/coins. Возвращает: строку.
 */
export const coinRowKey = (c) => {
  const key = c.asset.bsc_contract
    ? c.asset.bsc_contract.toLowerCase()
    : `${c.asset.ticker}@${(c.presence ?? []).map((p) => p.venue).join(',')}`;
  return c.asset.chain ? JSON.stringify([c.asset.chain, key]) : key;
};

/** События адаптера могут содержать адрес без тега сети. Тогда сеть задаёт площадка проверки. */
export function checkedRows(list, { type, data }) {
  const address = data?.asset?.bsc_contract?.toLowerCase();
  if (!address) return [];
  const ref = type === 'pool_check' ? JSON.stringify(data.pool) : undefined;
  const primary = list.filter((c) => c.asset.bsc_contract?.toLowerCase() === address && (
    data.asset.chain || !data.venue
      ? (c.asset.chain ?? null) === (data.asset.chain ?? null)
      : (c.dex_venues ?? c.presence?.map((p) => p.venue) ?? []).includes(data.venue)
  ));
  if (!ref || !primary.length) return primary;
  const related = list.filter((c) => c.asset.bsc_contract && c.pools?.some((p) =>
    p.venue === data.venue && JSON.stringify(p.pool) === ref));
  return [...new Set([...primary, ...related])];
}

/**
 * Решение 211: тикеры монеты — показной первым, затем уникальные тикеры площадок (Presence.ticker).
 * Принимает: монету из GET /api/coins. Возвращает: список строк.
 */
export const coinTickers = (c) => [...new Set([c.asset.ticker, ...(c.presence ?? []).map((p) => p.ticker).filter(Boolean)])];

/** Имя монеты «NMT / NETMIND» (решение 211). Принимает: монету из GET /api/coins. Возвращает: строку. */
export const coinTitle = (c) => coinTickers(c).join(' / ');
