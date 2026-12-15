<!--
  Файл: ui/src/components/DayNets.svelte
  Что делает: решение 534 (шаг 9 плана сетей) — итог дня по сетям (новая база): у каждой сети свой итог (факт + оценка
    позиций), своя валюта (dex.net_currency) и свой лимит дня risk.max_daily_loss_total_usd (вкладка сети → вся
    система); итоги сетей не складываются. Сетей несколько — превышение лимита сети останавливает только её (Risk.chain_off,
    снимется сама с новым днём UTC или «Старт <сеть>»). Данные — Risk.day.nets (GET /api/control); старая база — пусто,
    компонент ничего не показывает.
    На вкладке сети (pages/Venues.svelte, площадка DEX — chain = её dex.chain): только её строка и пауза сети — «Старт /
    Стоп <сеть>» (решение 432, Risk.chains; сетей в процессе меньше двух — кнопок нет, как на плашке).
  Кто вызывает: components/ControlBar.svelte (все сети), pages/Venues.svelte (вкладка сети).
  От чего зависит: lib/control.svelte.js (control, setChain), lib/labels.js (showTime).
  Настройки: risk.max_daily_loss_total_usd (только показ; задаётся на вкладке сети — «Площадки» → площадка DEX сети).
-->
<script>
  import { control, setChain } from '../lib/control.svelte.js';
  import { showTime } from '../lib/labels.js';

  /** chain — id сети (вкладка сети); не задан — все сети. */
  let { chain = null } = $props();

  const nets = $derived(Object.entries(control.data?.day?.nets ?? {}).filter(([c]) => !chain || c === chain));
  /** Пауза сети (решение 432): строка сети в Risk.chains — только на вкладке сети. */
  const run = $derived(chain ? (control.data?.chains ?? []).find((c) => c.id === chain) : null);
</script>

{#each nets as [c, x] (c)}
  <div class={x.limit?.exceeded || x.stopped ? 'err' : 'muted'}>
    Сеть <strong>{c}</strong>: итог {x.result_usd} {x.currency} (факт {x.final_usd}, оценка позиций {x.provisional_usd}) ·
    {#if x.limit}
      лимит дня сети {x.limit.loss_usd} из {x.limit.max_usd} {x.currency}{#if x.limit_reset} (сброшен в {showTime(x.limit_reset.at)}){/if}{#if x.limit.exceeded} — достигнут{/if}
    {:else}
      лимит дня сети не задан (risk.max_daily_loss_total_usd на вкладке сети или у всей системы)
    {/if}
    {#if x.stopped}<span> — сеть остановлена: {x.stopped}</span>{/if}
  </div>
{/each}
{#if run}
  <div class="row inline">
    <strong class={run.running ? '' : 'muted'}>Сеть {run.id}: {run.running ? 'в работе' : 'стоит'}</strong>
    {#if run.why}<span class="muted">({run.why})</span>{/if}
    <button disabled={control.busy || run.running} onclick={() => setChain(run.id, true)}>Старт {run.id}</button>
    <button class="quiet" disabled={control.busy || !run.running} onclick={() => setChain(run.id, false)}>Стоп {run.id}</button>
  </div>
{/if}
