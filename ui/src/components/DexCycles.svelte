<!--
  Файл: ui/src/components/DexCycles.svelte
  Что делает: карточки сигналов циклов DEX ↔ DEX (решение 85, фаза сигнала) на «Живом экране»: по каждой площадке-DEX
    из GET /api/venues/{id}/dex-cycles — базовая монета, ОПТИМАЛЬНЫЙ вход (решение 124) и чистая прибыль на нём (через fmt.js), маршрут цикла по шагам
    (пул, вид, комиссия), флаг «исполнимо / нет» + причина. Пусто — направление выключено (dex_dex.enabled) или циклов
    нет. Площадки-DEX берутся из GET /api/venues/kinds (ответ 400 по площадке — не DEX, пропускается). Обновляется на
    старте, по кнопке «Обновить» и при переподключении (lagged); исполнение — ядром при dex_dex.execute (решение 124).
    Этап 7 (решения 565, 566): режим круга — «с кошелька» или «займ» (кредитор и комиссия займа, cycle.flash); суммы
    прибыли — в базе, пороги — в USD-монете сети. Ниже — блок «Копилка выручки» (DexProceeds.svelte, решение 571).
    Решение 620: кошелёк, которым цикл пошёл бы сейчас, или причина, почему кошелька нет (cycle.wallet; тот же выбор, что у
    сделки; если базы на нём нет, сделка возьмёт следующий свободный).
    Почему кругов нет (не задан якорь, нет кредитора, все кошельки заняты, пул в сделке другого кошелька) — журнал
    core.cycle / core.cycle_scan и экран «DEX ↔ DEX: вселенная» (итог прохода).
  Кто вызывает: pages/Live.svelte.
  От чего зависит: lib/api.js, lib/live.svelte.js, lib/fmt.js, lib/settings.svelte.js (тикер газа площадки — gasTicker), lib/coinLabels.js (poolRefText), lib/labels.js (вид пула),
    components/CopyAddr.svelte, components/NoData.svelte, components/ErrorText.svelte.
  Настройки: нет (dex_dex.* — экран «Настройки»).
-->
<script>
  import { get, seg } from '../lib/api.js';
  import { onLive, lagFor } from '../lib/live.svelte.js';
  import { flight } from '../lib/flight.js';
  import { fmtPrice } from '../lib/fmt.js';
  import { poolRefText } from '../lib/coinLabels.js';
  import { poolKindLabel } from '../lib/labels.js';
  import { store, valueKey, gasTicker } from '../lib/settings.svelte.js';
  import CopyAddr from './CopyAddr.svelte';
  import NoData from './NoData.svelte';
  import ErrorText from './ErrorText.svelte';
  import DexProceeds from './DexProceeds.svelte';

  let cycles = $state([]);
  let error = $state('');
  let note = $state('');

  /** Перечитывает сигналы циклов по всем площадкам-DEX (signal — отмена). Ошибка — в error; отмена — ничего. */
  async function read(signal) {
    try {
      const venues = await get('/api/venues/kinds', signal);
      const dexes = venues.filter((v) => v.kind === 'Dex');
      const lists = await Promise.all(
        dexes.map(async (v) => {
          try {
            return await get(`/api/venues/${seg(v.id)}/dex-cycles`, signal);
          } catch (e) {
            if (e.aborted) throw e;
            // 400 — площадка не DEX (гонка списка): пропускаем; прочее — показываем.
            if (e.status !== 400) note = e.message;
            return [];
          }
        }),
      );
      cycles = lists.flat();
      error = '';
    } catch (e) {
      if (!e.aborted) error = e.message;
    }
  }
  /** Один запрос в полёте (lib/flight.js); уход со страницы — отмена. */
  const reload = flight(read);

  $effect(() => {
    reload();
    const off = onLive((msg) => {
      if (lagFor(msg, 'core')) reload();
    });
    return () => {
      off();
      reload.cancel();
    };
  });

  /** Аудит 28.11.2026: обёртка монеты газа площадки — «W» + dex.gas_ticker (WBNB у BSC, WETH у Base/Ethereum);
   *  тикер не задан — «обёртка монеты газа». Принимает: id площадки. Возвращает: подпись. */
  const wrapped = (v) => (store.values[valueKey('dex.gas_ticker', { kind: 'Venue', id: v })] ? `W${gasTicker(v)}` : 'обёртка монеты газа');

  /** Маршрут строкой: «Pancake V3 0x… → Uniswap V3 0x…». */
  const routeText = (c) => c.hops.map((h) => `${poolKindLabel(h.kind)} ${poolRefText(h.pool)}`).join(' → ');
</script>

<div class="row">
  <button onclick={reload}>Обновить</button>
  <span class="muted">Сигнал (решение 85). Исполнение — dex_dex.execute (решение 124): ядро само подбирает вход и торгует исполнимые прибыльные циклы; проверить без денег — «Ручное управление» → «Сухая сделка DEX» → «цикл».</span>
</div>
<ErrorText text={error} />
<NoData text={note} />

{#each cycles as c, i (`${c.venue}-${i}`)}
  <article class="card" class:hl={c.net_profit != null && Number(c.net_profit) > 0}>
    <header>
      <strong>{c.base_ticker}</strong>
      <CopyAddr addr={c.base} />
      <code>{c.venue}</code>
      {#if c.executable && c.net_profit != null && Number(c.net_profit) <= 0}<span class="tag">убыточен — не торгуется</span>{:else if c.executable}<span class="tag ok">исполнимо</span>{:else}<span class="tag err">сигнал</span>{/if}
      <span class="muted">блок {c.block}</span>
      {#if c.flash}<span class="tag">займ у {c.flash.lender}, комиссия {fmtPrice(c.flash.fee_base)} {c.base_ticker}</span>{:else}<span class="tag">с кошелька</span>{/if}
      {#if c.wallet?.name}<span class="tag">кошелёк: {c.wallet.name}</span>{:else if c.wallet?.why}<span class="tag err">кошелька нет: {c.wallet.why}</span>{/if}
    </header>
    <p>
      {#if c.net_profit != null && Number(c.net_profit) <= 0}Выгодного входа нет, наименее убыточный{:else}Лучший вход{/if}
      <strong>{fmtPrice(c.input)}</strong> {c.base_ticker}
      <span class="muted">(предел — {c.flash ? 'dex_dex.loan_max_usd и запас кредитора' : 'лимит сделки за свои деньги'})</span>
      → получено {fmtPrice(c.output)}; валовая {fmtPrice(c.gross_profit)}
    </p>
    <p>
      {#if c.net_profit != null}
        Чистая прибыль на нём: <strong class={Number(c.net_profit) > 0 ? 'ok' : 'err'}>{fmtPrice(c.net_profit)} {c.base_ticker}</strong>
        <span class="muted">(затраты {fmtPrice(c.bnb_cost)} {gasTicker(c.venue)} ≈ {fmtPrice(c.bnb_cost_in_base)} {c.base_ticker})</span>
      {:else}
        <span class="warn-text">чистая прибыль не посчитана: газ/чаевые нечем перевести в {c.base_ticker} (нет пула база ↔ {wrapped(c.venue)})</span>
        <span class="muted">— затраты {fmtPrice(c.bnb_cost)} {gasTicker(c.venue)}</span>
      {/if}
    </p>
    {#if !c.executable && c.exec_note}
      <p class="warn-text">Не исполнимо как есть: {c.exec_note}</p>
    {/if}
    <p class="route">Маршрут: {routeText(c)}</p>
    {#each c.hops as h (h.index)}
      <p class="leg muted">{h.index}. {poolKindLabel(h.kind)} <code>{poolRefText(h.pool)}</code> — комиссия {fmtPrice(h.fee_pct)}%{#if Number(h.hook_pct) !== 0}, крючок {fmtPrice(h.hook_pct)}%{/if}, газ {h.gas_units}</p>
    {/each}
  </article>
{:else}
  <p class="muted">Сигналов циклов нет: направление выключено (dex_dex.enabled) или прибыльных циклов не найдено.</p>
{/each}

<DexProceeds />

<style>
  .row { display: flex; gap: 10px; align-items: baseline; margin: 6px 0; }
  .card p { margin: 4px 0; }
  .card p.route { overflow-wrap: anywhere; }
  .card p.leg { margin: 2px 0 2px 16px; font-size: 0.95em; }
  .tag.ok { color: var(--ok); } .tag.err { color: var(--err); }
</style>
