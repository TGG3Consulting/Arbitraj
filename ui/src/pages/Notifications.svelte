<!--
  Файл: ui/src/pages/Notifications.svelte
  Что делает: экран «Уведомления» — подключение Telegram (адрес Bot API, ID чата, таймаут HTTP,
    токен бота — переход к секрету на экране «Разблокировка», «Проверить подключение» → POST /api/check/telegram),
    решение 176 — чаты ролей («Управление», «Общий», «Сделки», «Неудачные»; решение 253, дополнение t85 — «Аккаунты»):
    у каждой ID чата, разрешённые
    пользователи, токен бота (секрет) и «Проверить подключение» с тестовым сообщением (POST /api/check/telegram/{роль});
    настройки чата «Управление» (лайв-обновление, срок экранов, доли перевода);
    события из схемы (schema.events) по группам: по каждому вкл/выкл
    (notify.event.enabled; «нет» — только «Журнал», решение 251), площадки (notify.event.venues, пусто — все),
    условие (notify.event.condition).
  Решение 497 (spec-T А): блок «Очередь Telegram» — длина каждой полосы, чаты на паузе 429, потери за сутки
    (GET /api/notify/queue, кнопка «Обновить»), поля notify.queue_alert_repeat_s, notify.retry_max,
    notify.chat_min_interval_ms.
  Кто вызывает: App.svelte.
  От чего зависит: lib/settings.svelte.js, lib/secrets.svelte.js, lib/router.svelte.js,
    components/SettingEditor.svelte, CheckConnection.svelte.
  Настройки: notify.*, http.timeout_ms; секрет telegram.bot_token.
-->
<script>
  import { store, defOf } from '../lib/settings.svelte.js';
  import { secrets, TELEGRAM_TOKEN as TOKEN, TELEGRAM_ROLES } from '../lib/secrets.svelte.js';
  import { href } from '../lib/router.svelte.js';
  import SettingEditor from '../components/SettingEditor.svelte';
  import CheckConnection from '../components/CheckConnection.svelte';
  import { get } from '../lib/api.js';

  // Имена настроек и секрета — из каталога бэкенда (src/settings/catalog.rs, src/secrets/mod.rs).
  const CONNECTION = ['notify.telegram_api_url', 'notify.telegram_chat', 'http.timeout_ms'];
  const CONTROL = ['notify.live_refresh_s', 'notify.live_idle_s', 'notify.dialog_ttl_s', 'notify.transfer_pct'];
  // Решение 497 (spec-T А): очередь Telegram — повтор алерта застревания, повторы и темп при 429.
  const QUEUE = ['notify.queue_alert_repeat_s', 'notify.retry_max', 'notify.chat_min_interval_ms'];
  let tgQueue = $state(null);
  let tgQueueErr = $state('');
  /** Состояние очереди уведомлений (GET /api/notify/queue). */
  async function loadQueue() {
    try {
      tgQueue = await get('/api/notify/queue');
      tgQueueErr = '';
    } catch (e) {
      tgQueueErr = String(e?.message ?? e);
    }
  }
  $effect(() => { loadQueue(); });
  const PER_EVENT = { enabled: 'notify.event.enabled', venues: 'notify.event.venues', condition: 'notify.event.condition' };

  const outbound = [
    {
      code: 'duty', title: 'Дежурный', token: 'telegram.duty_bot_token',
      info: 'Алерт приходит по проблемной сделке, когда достигнут хотя бы один заданный порог. Размер ордера проверяется и при отсутствии оценки убытка.',
      fields: [
        ['telegram.duty_chat_ids', 'ID чатов через запятую'],
        ['telegram.duty_loss_pct', 'Порог убытка для дежурного, %'],
        ['telegram.duty_loss_usdt', 'Порог убытка для дежурного, USDT'],
        ['telegram.duty_order_size_usdt', 'Размер сделки для дежурного, USDT'],
      ],
    },
    {
      code: 'daily', title: 'Суточные автоотчёты', token: 'telegram.daily_bot_token',
      info: 'В каждый выбранный чат приходят все четыре Excel-отчёта за 24 часа до указанного времени.',
      fields: [
        ['telegram.daily_chat_ids', 'ID чатов через запятую'],
        ['telegram.daily_time_utc', 'Время отправки автоотчётов в UTC (ЧЧ:ММ)'],
      ],
    },
  ];

  const groups = $derived.by(() => {
    const out = new Map();
    for (const e of store.schema?.events ?? []) {
      if (!out.has(e.group)) out.set(e.group, []);
      out.get(e.group).push(e);
    }
    return [...out];
  });
  const tokenKnown = $derived(secrets.known.some((k) => k.name === TOKEN));
  const tokenEntered = $derived(secrets.status?.unlocked ? secrets.status.names.includes(TOKEN) : null);
  /** Введён ли секрет: true / false / null — видно после разблокировки. */
  const entered = (name) => (secrets.status?.unlocked ? secrets.status.names.includes(name) : null);
</script>

{#snippet setting(name, scope, label, options, unset = '')}
  {@const def = defOf(name)}
  {#if def}
    <SettingEditor {def} {scope} {label} {options} {unset} />
  {:else}
    <p class="err">Настройки {name} нет в схеме бэкенда.</p>
  {/if}
{/snippet}

<h1>Уведомления</h1>
{#if store.schema}
  <section class="card">
    <h2>Telegram</h2>
    {#each CONNECTION as name (name)}
      <p class="muted">{defOf(name)?.description}</p>
      {@render setting(name, { kind: 'Global' }, name)}
    {/each}
    <p class="row">
      Токен бота:
      {#if !tokenKnown}<span class="err">секрета {TOKEN} нет в списке бэкенда</span>
      {:else if tokenEntered === true}<span class="ok">введён</span>
      {:else if tokenEntered === false}<span class="unset">не введён</span>
      {:else}<span class="muted">введён ли — видно после разблокировки</span>{/if}
      <a href={href('unlock', TOKEN)}>Ввести или заменить на экране «Разблокировка»</a>
    </p>
    <CheckConnection url="/api/check/telegram" />
  </section>

  <section class="card">
    <h2>Telegram: чаты ролей (решения 176, 253)</h2>
    <p class="muted">
      «Управление» — меню кнопками (состояние, балансы и «Продать», перевод USDT); «Общий» — чат выше, без изменений;
      «Сделки» — только плюсовые закрытые сделки; «Неудачные» — записи «Ручного управления» с кнопками и минусовые
      закрытия; «Аккаунты» — алерты «проблема в аккаунте биржи» и «лимит вывода исчерпан — биржа на паузе» (задан —
      в «Общий» они не идут). Чат не задан — роли нет. Один бот может вести несколько чатов (тот же токен). Пользователи не заданы —
      кнопки принимаются от любого участника чата.
    </p>
    {#each TELEGRAM_ROLES as r (r.code)}
      <article class="card">
        <header><strong>{r.title}</strong></header>
        {#if r.code !== 'general'}{@render setting(r.chat, { kind: 'Global' }, r.chat)}{/if}
        {#if r.users}{@render setting(r.users, { kind: 'Global' }, r.users)}{/if}
        <p class="row">
          Токен бота <code>{r.token}</code>:
          {#if entered(r.token) === true}<span class="ok">введён</span>
          {:else if entered(r.token) === false}<span class="unset">не введён</span>
          {:else}<span class="muted">введён ли — видно после разблокировки</span>{/if}
          <a href={href('unlock', r.token)}>Ввести или заменить</a>
        </p>
        <CheckConnection url={`/api/check/telegram/${r.code}`} />
      </article>
    {/each}
    <h3>Чат «Управление»</h3>
    {#each CONTROL as name (name)}
      <p class="muted">{defOf(name)?.description}</p>
      {@render setting(name, { kind: 'Global' }, name)}
    {/each}
  </section>

  {#each outbound as channel (channel.code)}
    <section class="card">
      <h2>{channel.title}</h2>
      <p>{channel.info}</p>
      {#each channel.fields as field (field[0])}
        {@render setting(field[0], { kind: 'Global' }, field[1])}
      {/each}
      <p class="row">
        Токен бота
        {#if entered(channel.token) === true}<span class="ok">введён</span>
        {:else if entered(channel.token) === false}<span class="unset">не введён</span>{/if}
        <a href={href('unlock', channel.token)}>Ввести или заменить</a>
      </p>
      <p class="muted">Проверка отправит {channel.code === 'daily' ? 'небольшой тестовый файл' : 'тестовое сообщение'} в каждый указанный чат.</p>
      <CheckConnection url={`/api/check/telegram/${channel.code}`} />
    </section>
  {/each}

  <section class="card">
    <h2>Очередь Telegram (решение 497)</h2>
    {#if tgQueueErr}<p class="err">Состояние очереди не получено: {tgQueueErr}</p>{/if}
    {#if tgQueue}
      <p class="row">Важная: <strong>{tgQueue.urgent}</strong> · повтор алерта: <strong>{tgQueue.repeat}</strong> · обычная: <strong>{tgQueue.normal}</strong></p>
      <p class="row">Потеряно за сутки: <strong>{tgQueue.lost_day}</strong> (с запуска {tgQueue.lost_total}) · застрявших кошельков в алерте: <strong>{tgQueue.stalled}</strong></p>
      {#if tgQueue.paused.length}
        {#each tgQueue.paused as p (p.chat)}<p class="row">Чат <code>{p.chat}</code> на паузе ещё {p.secs} с (ответ 429)</p>{/each}
      {:else}<p class="muted">Чатов на паузе нет.</p>{/if}
    {/if}
    <button onclick={loadQueue}>Обновить</button>
    {#each QUEUE as name (name)}
      <p class="muted">{defOf(name)?.description}</p>
      {@render setting(name, { kind: 'Global' }, name)}
    {/each}
  </section>

  <h2>События</h2>
  <p class="muted">
    Площадки: ничего не отмечено — для всех. Условие проверяется с этапа 5 (формат условия утверждается там),
    до этого не влияет на отправку. «Присылать» = нет — в Telegram не уходит, но пишется в «Журнал» одной записью (вид —
    код события, пометка «в Telegram не отправлено»), если место события само уже не пишет ту же запись (решение 251).
  </p>
  {#each groups as [group, events] (group)}
    <h3>{group}</h3>
    {#each events as ev (ev.code)}
      <article class="card">
        <header><strong>{ev.title}</strong> <code>{ev.code}</code></header>
        {@render setting(PER_EVENT.enabled, { kind: 'Event', id: ev.code }, 'присылать', null, store.schema.events_on?.includes(ev.code) ? 'включено (по умолчанию)' : '')}
        {@render setting(PER_EVENT.venues, { kind: 'Event', id: ev.code }, 'площадки', store.venues)}
        {@render setting(PER_EVENT.condition, { kind: 'Event', id: ev.code }, 'условие (с этапа 5)', null)}
      </article>
    {/each}
  {/each}
{:else}
  <p class="muted">Загружаю схему…</p>
{/if}
