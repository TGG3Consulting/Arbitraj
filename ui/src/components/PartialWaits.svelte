<!--
  Файл: ui/src/components/PartialWaits.svelte
  Что делает: решение 588 — таблица «Частичные покупки — ждут разбора другой сделки» экрана «Ручное управление»: записи вида
    PartialWait (core/manual_own/partial_row.rs) с кнопками «Продать на бирже сейчас» и «Беру на себя». Ждущих нет — таблицы нет.
  Кто вызывает: pages/Manual.svelte.
  От чего зависит: records из GET /api/manual; buttons — сниппет кнопок записи (Manual.svelte).
-->
<script>
  let { records, buttons } = $props();
  const rows = $derived(records.filter((r) => r.kind === 'PartialWait'));
</script>

{#if rows.length}
  <h2>Частичные покупки — ждут разбора другой сделки</h2>
  <p class="muted">Куплено меньше плана, а исход продажи этой монеты в другой сделке неизвестен: бот не везёт и не продаёт, пока вы не разберёте ту сделку. Не ждать: «Продать на бирже сейчас» — по рынку там, где монеты лежат (порог убытка не проверяется; нет цены — откажет, сделка ждёт дальше); «Беру на себя» — монеты ваши, работает и без цены.</p>
  <table>
    <thead><tr><th>Сделка</th><th>Площадка</th><th>Почему ждёт</th><th></th></tr></thead>
    <tbody>
      {#each rows as r (r.key)}
        <tr>
          <td><code>{r.deal_id}</code></td><td>{r.venue}</td><td title={r.text}>{r.reason_full}</td>
          <td class="row">{@render buttons(r.key)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}
