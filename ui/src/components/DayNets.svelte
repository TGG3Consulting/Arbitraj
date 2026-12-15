<!--
  Файл: ui/src/components/DayNets.svelte
  Что делает: решение 534 (шаг 9 плана сетей) — итог дня по сетям (новая база): у каждой сети свой итог (факт + оценка
    позиций), своя валюта (dex.net_currency) и свой лимит дня risk.max_daily_loss_total_usd (вкладка сети → вся
    система); итоги сетей не складываются. Сетей несколько — превышение лимита сети останавливает только её (Risk.chain_off,
    снимется сама с новым днём UTC или «Старт <сеть>»). Данные — Risk.day.nets (GET /api/control); старая база — пусто,
    компонент ничего не показывает.
  Кто вызывает: components/ControlBar.svelte.
  От чего зависит: lib/control.svelte.js, lib/labels.js (showTime).
  Настройки: risk.max_daily_loss_total_usd (только показ; задаётся на вкладке сети — «Площадки» → площадка DEX сети).
-->
<script>
  import { control } from '../lib/control.svelte.js';
  import { showTime } from '../lib/labels.js';

  const nets = $derived(Object.entries(control.data?.day?.nets ?? {}));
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
