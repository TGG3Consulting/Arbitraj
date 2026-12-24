<!--
  Файл: ui/src/components/LiveCoinModal.svelte
  Что делает: всплывающее окно монеты «Живого экрана» (Issue #33): полный адрес контракта с кнопкой
    «Копировать»; по каждому направлению — точные цены покупки и продажи, объём сравнения, точный спред
    и порог комиссий, состояние фильтра шума и полная причина (каждая причина с новой строки), сколько
    обновлений подряд выше порога, с какого времени и время обновления. Рядом с точной ценой — коротко
    (6 значащих). Данные — те же SpreadView из GET /api/spreads и сообщений spread (без новых полей бэкенда); окно обновляется вживую.
  Кто вызывает: components/LiveCoins.svelte.
  От чего зависит: lib/coreLabels.js, lib/coinNames.svelte.js, lib/fmt.js, lib/labels.js, lib/api.js, components/Modal.svelte, CopyAddr.svelte.
  Настройки: нет.
-->
<script>
  import { uniqBy } from '../lib/uniq.js';
  import { spreadState, spreadShort, spreadReason } from '../lib/coreLabels.js';
  import { coinName } from '../lib/coinNames.svelte.js';
  import { reasonLines, fmtPrice } from '../lib/fmt.js';
  import { showTime } from '../lib/labels.js';
  import Modal from './Modal.svelte';
  import CopyAddr from './CopyAddr.svelte';
  import { request } from '../lib/api.js';

  /**
   * row — строка монеты (liveGrid.coinRows); legs — направления колонок [{buy, sell, key}];
   * missing(row, leg) — причина, если направления нет в данных; onclose() — закрыть окно.
   */
  let { row, legs, missing, onclose } = $props();

  // Решение 528: «Снять паузу» направления, ждущего пополнения биржи покупки (POST /api/route_funds/release).
  let released = $state('');
  async function releaseFunds(venue) {
    try {
      const r = await request('POST', '/api/route_funds/release', { venue });
      released = `пауза снята, направлений: ${r.released}`;
    } catch (e) {
      released = `ошибка: ${e.message ?? e}`;
    }
  }
</script>

<Modal title={coinName(row.asset)} {onclose}>
  <h4>Адрес контракта{row.asset.chain ? ` в сети ${row.asset.chain}` : ''}</h4>
  <CopyAddr addr={row.asset.bsc_contract} />

  {#each uniqBy(legs, (leg) => leg.key) as leg (leg.key)}
    {@const v = row.legs[leg.key]}
    <section class="card">
      <h3>Купить на {leg.buy} → продать на {leg.sell}</h3>
      {#if !v}
        <p class="muted">{missing(row, leg)}</p>
      {:else}
        {@const st = spreadShort(v.state)}
        {@const why = reasonLines(spreadReason(v.state))}
        <dl>
          <dt>Состояние</dt>
          <dd class={st.cls}>{st.icon} {why.length ? st.text : spreadState(v.state).text}</dd>
          {#if why.length}
            <dt>Причина</dt>
            <dd><ul class="why">{#each why as line, i (i)}<li>{line}</li>{/each}</ul></dd>
          {/if}
          {#if v.state?.FundsWait}
            <dt>Пауза</dt>
            <dd>
              <button onclick={() => releaseFunds(v.state.FundsWait.venue)}>Снять паузу</button>
              {#if released}<span class="muted"> {released}</span>{/if}
            </dd>
          {/if}
          <dt>Спред</dt>
          <dd><code>{v.spread_pct ?? '—'}</code>{v.spread_pct != null ? ' %' : ''}</dd>
          <dt>Порог комиссий</dt>
          <dd><code>{v.prices?.fees_pct ?? '—'}</code>{v.prices ? ' %' : ''}</dd>
          <dt>Цена покупки на {leg.buy}</dt>
          <dd><code>{v.prices?.buy ?? '—'}</code>{#if v.prices} <span class="muted">≈ {fmtPrice(v.prices.buy)}</span>{/if}</dd>
          <dt>Цена продажи на {leg.sell}</dt>
          <dd><code>{v.prices?.sell ?? '—'}</code>{#if v.prices} <span class="muted">≈ {fmtPrice(v.prices.sell)}</span>{/if}</dd>
          <dt>Объём сравнения</dt>
          <dd><code>{v.prices?.qty ?? '—'}</code>{v.prices ? ` ${row.asset.ticker}` : ''}</dd>
          <dt>Выше порога</dt>
          <dd>
            {#if v.above_since}с {showTime(v.above_since)}, обновлений подряд: {v.updates}{:else}нет{/if}
          </dd>
          <!-- Решения 317, 318: что запустило пересчёт и сколько не менялись уровни стакана биржи на объёме сравнения. -->
          <dt>Пересчёт запустил</dt>
          <dd>
            {v.trigger === 'Pool' ? 'событие пула' : v.trigger === 'Timer' ? 'таймер дозревания (signal.hold_timer)' : v.trigger === 'MidPool' ? 'событие промежуточного пула маршрута (signal.mid_pool_wake)' : 'тик биржи'}
            {#if v.skipped_hold}<span class="ok"> — кандидат без удержания (signal.dex_event_skip_hold)</span>{/if}
          </dd>
          {#if v.pool_at}
            <!-- Решение 322: замер «событие пула пришло в ядро → пересчёт начат». -->
            <dt>Событие пула</dt>
            <dd>блок <code>{v.pool_block ?? '—'}</code>, пришло в {showTime(v.pool_at)}{#if v.eval_started}, пересчёт начат в {showTime(v.eval_started)}{/if}</dd>
          {/if}
          {#if v.ripen_at}
            <dt>Таймер дозревания</dt>
            <dd>пересчёт в {showTime(v.ripen_at)} (signal.hold_timer)</dd>
          {/if}
          {#if v.cex_still_ms != null}
            <dt>Стакан биржи стоит</dt>
            <dd><code>{v.cex_still_ms}</code> мс <span class="muted">(уровни на объёме сравнения не менялись)</span></dd>
          {/if}
          <dt>Обновлено</dt>
          <dd>{showTime(v.at)}</dd>
        </dl>
      {/if}
    </section>
  {/each}
</Modal>

<style>
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 4px 16px; margin: 0; }
  dt { color: var(--muted); }
  dd { margin: 0; overflow-wrap: anywhere; }
  .why { margin: 0; padding-left: 18px; }
  .why li { margin: 2px 0; }
  h3 { margin-top: 0; }
</style>
