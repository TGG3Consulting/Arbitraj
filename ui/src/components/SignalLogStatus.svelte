<!--
  Файл: ui/src/components/SignalLogStatus.svelte
  Что делает: этап 3 полного цикла — блок «Журнал сигналов» на «Живом экране»: пишется ли журнал сигналов и решений без
    свёртки (signal_log.enabled), сколько записано, ждёт записи, ПОТЕРЯНО (очередь signal_log.queue_max полна — расчёт
    не ждёт, запись теряется), не записано из-за места (signal_log.max_mb), занято места, почему поток записи не пишет.
    Ссылка — на категорию настроек «Журнал сигналов». Данные — GET /api/signal_log, кнопка «Обновить».
  Кто вызывает: pages/Live.svelte.
  От чего зависит: lib/api.js.
  Настройки: signal_log.* (показ и ссылка).
-->
<script>
  import { get } from '../lib/api.js';

  let s = $state(null);
  let error = $state('');
  const link = '#/settings/' + encodeURIComponent('Журнал сигналов');

  /** Перечитывает состояние. Ошибка — в error. */
  async function read() {
    try {
      s = await get('/api/signal_log');
      error = '';
    } catch (e) {
      error = e.message;
    }
  }
  $effect(() => {
    read();
  });
  const mb = (b) => (b / 1048576).toFixed(1);
</script>

<div class="banner muted" role="status">
  <strong>Журнал сигналов</strong>:
  {#if error}
    ошибка: {error}
  {:else if !s}
    загружаю…
  {:else if !s.enabled}
    выключен (signal_log.enabled не «да» или не задана)
  {:else}
    записано {s.written}, ждёт {s.queued}, <strong class:bad={s.lost > 0}>потеряно {s.lost}</strong>, нет места {s.no_space},
    занято {mb(s.used_bytes)} МБ{#if s.off} — не пишется: {s.off}{/if}
  {/if}
  <button onclick={read}>Обновить</button> <a href={link}>Настройки</a>
</div>

<style>
  .bad { color: #b91c1c; }
</style>
