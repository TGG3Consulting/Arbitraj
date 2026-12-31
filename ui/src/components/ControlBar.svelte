<!--
  Файл: ui/src/components/ControlBar.svelte
  Что делает: плашка режима системы на всех экранах (решение 46): «Стоп» (после запуска — до команды «Старт»),
    «В работе», «Пауза» и причина; кнопки «Старт», «Пауза», «Стоп»; паузы площадок и карантины монет
    с кнопками снятия; итог дня — всего, факт и оценка позиций, неразобранные оценки сделок (решения 53, 152: стоимость
    монет по рынку − вложено; «цены нет» — худший случай, вся сумма); лимит дня «X из Y» и кнопка «Сбросить лимит дня»
    с подтверждением (решение 153); остановлена по лимиту, а лимит уже не превышен — подсказка «можно нажать «Старт»».
    Решение 258 (было — по площадке, решение 173): итог дня по направлениям «площадка × тип» (факт / оценка / лимит /
    пауза, «Снять паузу» и «Сбросить лимит дня» направления — DayVenues.svelte); пауза по убытку дня — только этого
    направления (Risk.pair_paused), паузы площадки — отдельно (venue_paused). Общий лимит — «Стоп» всей системы
    (risk.max_daily_loss_total_usd), его «Сбросить лимит дня» сбрасывает всю систему и все направления.
    Решение 225: у паузы — кто поставил: поставленную ботом (venue_auto, mode_auto, пауза по убытку дня) бот снимает сам —
    подпись «снимется сама …»; «исход неизвестен» и паузу человека снимает только человек.
    Решение 253, дополнение t85: пауза «лимит вывода исчерпан» (WithdrawLimit) — снимает только человек после сброса
    лимита (время сброса биржа не сообщает).
    Решение 230: паузы кошельков DEX от сверки (wallet_paused) — строка кошелька с кнопкой «Снять паузу»
    (POST /api/control/wallet/{id}/resume); снимается и сама, когда балансы кошелька сойдутся.
    Решение 432: две сети и больше (Risk.chains) — строка «Сети:» с «Старт <сеть>» / «Стоп <сеть>» (POST
    /api/control/chain/{id}): новые сделки остановленной сети не начинаются, идущие доводятся; «Старт (все сети)» —
    общий. Одна сеть — плашка прежняя.
    Решение 536: выключенная сеть (venue.enabled = нет у её площадки DEX; Risk.chains[].off) — «выключена» с причиной,
    кнопки сети неактивны (включить — venue.enabled = да на вкладке сети, без перезапуска); включена одна сеть —
    кнопки сети неактивны, запуск и остановка — общими «Старт» / «Стоп».
    Решение 497 (W1): ошибки записи состояния кошелька подряд (wallet_persist) — строка кошелька со счётом.
    Команды уходят ядру (POST /api/control…) и пишутся в журнал.
  Кто вызывает: App.svelte.
  От чего зависит: lib/control.svelte.js, lib/coreLabels.js, lib/labels.js, components/DayVenues.svelte,
    components/DayNets.svelte (решение 534: итог и лимит дня по сетям в новой базе).
  Настройки: risk.max_daily_loss_usd, risk.max_daily_loss_total_usd (только показ; задаются на экране «Настройки»).
-->
<script>
  import { control, setMode, setChain, resumeVenue, resumeWallet, releaseCoin, resetDailyLimit } from '../lib/control.svelte.js';
  import { modeLabel } from '../lib/coreLabels.js';
  import { showTime } from '../lib/labels.js';
  import DayVenues from './DayVenues.svelte';
  import DayNets from './DayNets.svelte';

  const r = $derived(control.data);
  const cls = $derived(r?.mode === 'Running' ? 'run' : r?.mode === 'Paused' ? 'warn' : 'stop');
  const lim = $derived(r?.day?.limit);
  // Решение 432: сети площадок DEX (две и больше — кнопки по сети; одна — пусто, плашка прежняя).
  const chains = $derived(r?.chains ?? []);
  /** Решение 536: включённых сетей меньше двух — кнопки сети не действуют (ядро отказывает, net_off.rs). */
  const solo = $derived(chains.filter((c) => !c.off).length < 2);
  /** Решение 534: новая база — итог и лимит дня по сетям (Risk.day.nets); старая — нет поля. */
  const nets = $derived(Object.keys(r?.day?.nets ?? {}).length > 0);
  const reset = $derived(r?.day?.limit_reset);
  // Убыток для лимита до сброса: −итог дня в момент сброса (отрицательное — день был в плюсе).
  const before = $derived(reset ? -Number(reset.base_usd) : 0);

  /** Решение 225: подпись софтовой паузы площадки по виду отметки (NoFact / Errors / Rule / DepositUnread / WithdrawLimit / Outcome). */
  function autoNote(kind) {
    if (kind === 'Outcome') return 'исход неизвестен — снимает только человек';
    // Решение 562: биржа отдала запись депозита нашего перевода, бот её не разобрал.
    if (kind === 'DepositUnread') return 'биржа отдала запись депозита, бот её не разобрал — снимется сама, когда зачислятся переводы, которые её поставили; или человек, после проверки';
    // Решение 413 (третье ревью t198, С-Д): баланс биржи не читается — снимает первое успешное чтение баланса.
    if (kind === 'NoFact') return 'баланс биржи не читается: снимется сама при первом успешном чтении баланса';
    if (kind === 'WithdrawLimit') return 'лимит вывода исчерпан — снимите паузу после сброса лимита (время сброса биржа не сообщает)';
    if (kind === 'Errors') return 'поставил бот: снимется сама, когда проверка подключения пройдёт (через risk.errors_resume_after_s, дальше каждые risk.auto_resume_check_s)';
    return 'поставил бот: снимется сама, когда проверка подключения пройдёт (каждые risk.auto_resume_check_s)';
  }

  /** Решение 225: подпись софтового «Стоп» системы (DailyTotal / Rule). */
  function modeNote(m) {
    if (m.kind === 'DailyTotal') return 'поставил бот: снимется сам с новым днём (UTC)';
    const v = m.kind?.Rule?.venue ?? '';
    return `поставил бот: снимется сам, когда проверка подключения ${v} пройдёт (каждые risk.auto_resume_check_s)`;
  }

  /** «Сбросить лимит дня» — только после подтверждения. */
  function askReset() {
    const stopNote = r?.daily_stop ? '\nСистема остановлена по лимиту — после сброса она останется в «Стоп», запуск — кнопкой «Старт».' : '';
    // Решение 414 (ревью t199): у направлений с лимитом просадки сброс — новый слепок баланса.
    const draw = Object.values(r?.day?.pairs ?? {}).filter((x) => x.draw_on).map((x) => x.label);
    const drawNote = draw.length ? `\nНаправления с лимитом просадки (${draw.join(', ')}): будет снят новый слепок баланса (сразу, как у направления не будет идущих сделок, не дольше 2 минут), пик = новый слепок; их пауза по просадке снимется, когда слепок снят.` : '';
    const q = `Сбросить лимит дня — вся система и все направления площадок?\nДальше лимиты считают только убытки после этой отметки; паузы направлений по убытку дня снимаются. Итог дня, история и сделки не меняются.${drawNote}${stopNote}`;
    if (confirm(q)) resetDailyLimit();
  }
</script>

<div class="banner control {cls}" role="status">
  {#if r}
    <strong>Режим: {modeLabel(r.mode)}</strong>
    {#if r.reason}<span>— {r.reason}</span>{/if}
    {#if r.mode_auto && r.mode === 'Stopped'}<span class="muted">({modeNote(r.mode_auto)})</span>{/if}
    {#if !nets}
    <span class="muted" title="Оценка позиций — остановленные сделки и «Беру на себя»: стоимость монет по рынку площадки, где они лежат, минус вложено (решение 152); цены нет — худший случай (вся сумма). После разбора заменяется фактом">
      · итог дня {r.day.date}: {r.day.result_usd} USDT (факт {r.day.final_usd}, оценка позиций {r.day.provisional_usd})
    </span>
    {:else}
    <span class="muted">· итог дня {r.day.date} — по сетям, в валюте каждой сети (ниже)</span>
    {/if}
    <span class="row inline">
      <button disabled={control.busy || (r.mode === 'Running' && !chains.some((c) => !c.running && !c.off))} onclick={() => setMode('Running')}>{chains.length ? 'Старт (все сети)' : 'Старт'}</button>
      <button class="quiet" disabled={control.busy || r.mode !== 'Running'} onclick={() => setMode('Paused')}>Пауза</button>
      <button class="quiet" disabled={control.busy || r.mode === 'Stopped'} onclick={() => setMode('Stopped')}>Стоп</button>
    </span>
    {#if chains.length}
      <div>
        Сети:
        {#each chains as c (c.id)}
          <span class="row inline">
            <strong class={c.running ? '' : 'muted'}>{c.id}: {c.off ? 'выключена' : c.running ? 'в работе' : 'стоит'}</strong>
            {#if c.why}<span class="muted">({c.why})</span>{/if}
            <button disabled={control.busy || c.running || c.off || solo} onclick={() => setChain(c.id, true)}>Старт {c.id}</button>
            <button class="quiet" disabled={control.busy || !c.running || c.off || solo} onclick={() => setChain(c.id, false)}>Стоп {c.id}</button>
          </span>
        {/each}
      </div>
    {/if}
    <DayNets />
    <div class={lim?.exceeded ? 'err' : 'muted'}>
      {#if nets && !lim}
        Лимит дня — у каждой сети свой (строки сетей выше)
      {:else if lim}
        Общий лимит дня (Стоп всей системы): {lim.loss_usd} из {lim.max_usd} USDT{#if reset} (сброшен в {showTime(reset.at)}, до сброса {before >= 0 ? `проиграно ${before}` : `итог +${-before}`} USDT){/if}{#if lim.exceeded} — достигнут{/if}
      {:else}
        Общий лимит дня не задан (risk.max_daily_loss_total_usd) — общего стопа по убытку нет, действуют лимиты направлений
      {/if}
      <button class="quiet" disabled={control.busy} onclick={askReset}>Сбросить лимит дня (все)</button>
    </div>
    <DayVenues />
    {#if r.daily_stop && lim && !lim.exceeded}
      <div><strong>Лимит сейчас не превышен:</strong> {lim.loss_usd} из {lim.max_usd} USDT — остановка по лимиту снимется сама с новым днём (UTC), можно нажать «Старт».</div>
    {/if}
    {#each Object.entries(r.venue_paused) as [v, why] (v)}
      <div>Площадка <code>{v}</code> на паузе: {why} — все её направления{#if r.venue_auto?.[v]} <span class="muted">({autoNote(r.venue_auto[v].kind)})</span>{/if} <button class="quiet" onclick={() => resumeVenue(v)}>Снять паузу</button></div>
    {/each}
    {#each Object.entries(r.wallet_paused ?? {}) as [id, w] (id)}
      <div>Кошелёк «{w.name}» (<code>{w.venue}</code>, {id}) на паузе: {w.why} — {w.why.startsWith('откаты циклов подряд') && !w.why.includes('; также: ') ? 'новые круги DEX ↔ DEX этим кошельком не начинаются, сделки с биржами идут' : 'новые сделки этим кошельком не начинаются, остальные кошельки торгуют'} <span class="muted">(поставила сверка: снимется сама, когда балансы сойдутся — ledger.reconcile_confirm_rounds чистых кругов подряд)</span> <button class="quiet" onclick={() => resumeWallet(id)}>Снять паузу</button></div>
    {/each}
    {#each Object.entries(r.wallet_persist ?? {}) as [id, n] (id)}
      <div class="err">Кошелёк {id}: ошибок записи состояния в базу подряд — {n} <span class="muted">(решение 497: при wallet.persist_errors_max ошибках новые сделки этим кошельком не открываются; первая удачная запись снимает)</span></div>
    {/each}
    {#each Object.entries(r.day.provisional) as [deal, [usd, day]] (deal)}
      <div class="muted">Оценка позиции сделки <code>{deal}</code>{#if r.day.deal_pairs?.[deal]} ({r.day.pairs?.[r.day.deal_pairs[deal]]?.label ?? r.day.deal_pairs[deal]}){/if}: {usd} USDT (учтена {day}){#if r.day.unpriced?.includes(deal)} — <span class="err">цены нет: взят худший случай (вся сумма), у «Беру на себя» частичной покупки — цена покупки</span>{/if} — ждёт разбора</div>
    {/each}
    {#if r.day.waits_k?.length}
      <div class="muted">Ждёт K: {r.day.waits_k.length} — <code>{r.day.waits_k.join(', ')}</code> (в итог дня и просадку не входят, пока нет K валюты)</div>
    {/if}
    {#each r.quarantine as q, qi (`${q.id}|${qi}`)}
      <div>Монета <code title={q.id}>{q.label}</code> в карантине: {q.reason} <button class="quiet" onclick={() => releaseCoin(q.id)}>Снять карантин</button></div>
    {/each}
  {:else}
    <span class="muted">Режим системы неизвестен{control.error ? `: ${control.error}` : ' — загружаю…'}</span>
  {/if}
  {#if r && control.error}<span class="err">{control.error}</span>{/if}
</div>
