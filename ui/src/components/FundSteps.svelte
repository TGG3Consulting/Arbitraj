<!--
  Файл: ui/src/components/FundSteps.svelte
  Что делает: решение 577 — таблица «Деньги сделки — итог перевода неизвестен» экрана «Ручное управление»: записи книги денег
    сделки (records вида FundStep) с кнопками «Проверить снова и продолжить» и «Сверено: …». Вынесено из Manual.svelte
    дословно (решение 588, размер файла).
  Решение 611: ниже — «Переводы USDT — исход неизвестен» (записи вида UsdtMove, core/cash_transfer/row.rs) с кнопкой
    «Проверено, снять»; таких нет — таблицы нет.
  Решение 621: выше всех — «Переводы сделок дольше нормы» (записи вида TransferWait, core/manual_own/stop_row.rs) с кнопкой
    «Прекратить ожидание» (два подтверждения).
  Решение 770: «Обмен выручки — исход неизвестен» (записи вида CashSwap, core/cash_swap/hand.rs) с кнопкой «Обмена не было — обменять»; таких нет — таблицы нет.
  Кто вызывает: pages/Manual.svelte.
  От чего зависит: records из GET /api/manual; buttons — сниппет кнопок записи (Manual.svelte).
-->
<script>
  let { records, buttons } = $props();
  const moves = $derived(records.filter((r) => r.kind === 'UsdtMove'));
  const waits = $derived(records.filter((r) => r.kind === 'TransferWait'));
  const swaps = $derived(records.filter((r) => r.kind === 'CashSwap'));
</script>

{#if waits.length}
  <h2>Переводы сделок дольше нормы</h2>
  <p class="muted">Монеты выведены, а площадка их не зачисляет дольше transfer.max_time_s. Бот ждёт дальше. «Прекратить ожидание» останавливает сделку: место, монета и группа освобождаются, монеты бот не продаёт и не переводит. Придут позже — бот внесёт их в остановленную сделку или, если вы её уже закрыли, сообщит.</p>
  <table>
    <thead><tr><th>Сделка</th><th>Куда</th><th>Причина</th><th></th></tr></thead>
    <tbody>
      {#each waits as r (r.key)}
        <tr>
          <td title={r.text}><code>{r.deal_id}</code></td><td>{r.venue}</td><td class="err" title={r.text}>{r.reason_full}</td>
          <td class="row">{@render buttons(r.key)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}

<!-- Решение 577: книга денег сделки — шаг «итог неизвестен» (записи вида FundStep из records). -->
<h2>Деньги сделки — итог перевода неизвестен</h2>
<p class="muted">Внутренний перевод или вывод отправлен, а ответа нет и в истории биржи он не найден. Бот POST не повторяет и эти деньги не двигает. «Проверить снова и продолжить» — поиск в истории биржи с момента отправки до нажатия; «Сверено: …» — вы проверили на бирже сами.</p>
<table>
  <thead><tr><th>Сделка</th><th>Биржа</th><th>Шаг</th><th></th></tr></thead>
  <tbody>
    {#each records.filter((r) => r.kind === 'FundStep') as r (r.key)}
      <tr>
        <td><code>{r.deal_id}</code></td><td>{r.venue}</td><td class="err" title={r.reason_full}>{r.reason}</td>
        <td class="row">{@render buttons(r.key)}</td>
      </tr>
    {:else}
      <tr><td colspan="4" class="muted">Таких записей нет.</td></tr>
    {/each}
  </tbody>
</table>

{#if swaps.length}
  <h2>Обмен выручки — исход неизвестен</h2>
  <p class="muted">Ордер обмена отправлен, а чем он кончился, бот не узнал: он ищет ордер дальше и нового не ставит. Проверьте ордер на площадке. Не было — «Обмена не было — обменять»: бот ещё раз проверит сам и только потом обменяет.</p>
  <table>
    <thead><tr><th>Сделка</th><th>Где</th><th>Причина</th><th></th></tr></thead>
    <tbody>
      {#each swaps as r (r.key)}
        <tr>
          <td title={r.text}><code>{r.deal_id}</code></td><td>{r.venue}</td><td class="err" title={r.text}>{r.reason_full}</td>
          <td class="row">{@render buttons(r.key)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}

{#if moves.length}
  <h2>Переводы USDT — исход неизвестен</h2>
  <p class="muted">Перевод вне сделки (ваш или режим «отдельно») мог уйти, а итог боту неизвестен. Пока запись здесь, сам бот этому получателю USDT не шлёт, а ваш перевод той же парой площадок откажет. Проверьте обе площадки и нажмите «Проверено, снять».</p>
  <table>
    <thead><tr><th>Перевод</th><th>Откуда</th><th>Причина</th><th></th></tr></thead>
    <tbody>
      {#each moves as r (r.key)}
        <tr>
          <td title={r.text}><code>{r.deal_id}</code></td><td>{r.venue}</td><td class="err" title={r.text}>{r.reason_full}</td>
          <td class="row">{@render buttons(r.key)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}
