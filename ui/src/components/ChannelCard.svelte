<!--
  Файл: ui/src/components/ChannelCard.svelte
  Что делает: один канал отправки на экране «Каналы отправки» (решения 33, 41–44): название, открытый/закрытый,
    способы по документации, ссылки; состояние и статистика (отправлено, отклонено, в блоке, откатов, газ впустую —
    SendChannelStats; null — «нет данных»); все настройки области «канал» (вкл/выкл, адрес, способ — только из
    способов канала, мин. цена газа, чаевые — только если у канала они есть; у секвенсора Arbitrum — свои настройки
    отправки и без мин. цены газа, решение 436, ревью); ключ канала; «Проверить подключение».
  Кто вызывает: pages/Channels.svelte.
  От чего зависит: lib/settings.svelte.js, lib/sequencerUrl.js, lib/secrets.svelte.js, lib/labels.js, components/SettingEditor.svelte,
    SecretRow.svelte, CheckConnection.svelte.
  Настройки: все с областью Channel (channel.*, src/settings/catalog/send.rs); секрет из SendChannelInfo.secret.
-->
<script>
  import { uniq } from '../lib/uniq.js';
  import { store, gasTicker, valueKey } from '../lib/settings.svelte.js';
  import { sequencerWarning } from '../lib/sequencerUrl.js';
  import { secrets } from '../lib/secrets.svelte.js';
  import { methodLabel, channelState, showTime } from '../lib/labels.js';
  import SettingEditor from './SettingEditor.svelte';
  import SecretRow from './SecretRow.svelte';
  import CheckConnection from './CheckConnection.svelte';

  /** venue — id площадки DEX; channel — {info: SendChannelInfo, stats: SendChannelStats | null}. */
  let { venue, channel } = $props();
  const info = $derived(channel.info);
  const stats = $derived(channel.stats);
  const state = $derived(stats ? channelState(stats.state) : null);

  // Настройки чаевых (channel.tip_*) показываются только у каналов с чаевыми по документации (SendChannelInfo.tips).
  const TIP_PREFIX = 'channel.tip_';
  // Решение 436 (ревью): настройки, которые читает только канал вида «секвенсор Arbitrum» (send/ready.rs,
  // send/sequencer_cond.rs); у него же не читается минимум газа канала — он с узла (node/arb_min_gas.rs).
  // Решение 437 (1): метод отправки и срок sync — тоже только у секвенсора (send/seq_opts.rs). Решение 497 (К-3):
  // таймаут HTTP channel.http_timeout_ms читается у любого канала — показывается всем.
  const SEQUENCER_ONLY = [
    'channel.cond_time_window_s',
    'channel.submit_method',
    'channel.sync_timeout_ms',
  ];
  const NOT_SEQUENCER = ['channel.min_gas_price_gwei'];
  const byKind = (name) =>
    info.sequencer ? !NOT_SEQUENCER.includes(name) : !SEQUENCER_ONLY.includes(name);
  const defs = $derived(
    (store.schema?.settings ?? []).filter(
      (d) =>
        d.scopes.includes('Channel') &&
        !d.name.startsWith('channel.tip_matrix') &&
        (info.id.startsWith('eth_') || !d.name.startsWith('channel.off_for_')) && // решение 667: только строители Ethereum
        (info.tips || !d.name.startsWith(TIP_PREFIX)) &&
        byKind(d.name),
    ),
  );
  /** Способы канала в виде вариантов настройки: SendMethod «Single» ↔ вариант «single» (src/core/types/send.rs). */
  const methods = $derived(info.methods.map((m) => m.toLowerCase()));
  // Решение 670: Base и Arbitrum — адрес не официального секвенсора.
  const foreign = $derived(sequencerWarning(info.id, store.values[valueKey('channel.url', { kind: 'Channel', id: info.id })]));
  const secret = $derived(info.secret ? secrets.known.find((k) => k.name === info.secret) : null);
</script>

<article class="card">
  <header>
    <strong>{info.title}</strong> <code>{info.id}</code>
    <span class="tag">{info.private ? 'закрытый' : 'открытая отправка'}</span>
    <span class="muted">способы: {info.methods.map(methodLabel).join(', ') || '—'}; чаевые: {info.tips ? 'есть' : 'нет'}</span>
    {#each uniq(info.docs) as url (url)}<a href={url} target="_blank" rel="noreferrer noopener">документация</a>{/each}
  </header>

  {#if stats}
    <p>Состояние: <span class={state.ok ? 'ok' : 'err'}>{state.text}</span> <span class="muted">· {showTime(stats.updated_at)}</span></p>
    <table>
      <thead><tr><th class="num">Отправлено</th><th class="num">Отклонено</th><th class="num">В блоке (принял один)</th><th class="num">В блоке (принимали несколько)</th><th class="num">Откатов</th><th class="num">Газ впустую, {gasTicker(venue)}</th><th class="num">Отказов правилами подряд</th></tr></thead>
      <tbody><tr>
        <td class="num">{stats.sent}</td><td class="num">{stats.rejected}</td><td class="num">{stats.included}</td><td class="num">{stats.included_shared ?? 0}</td>
        <td class="num">{stats.reverted}</td><td class="num">{stats.gas_wasted_bnb}</td><td class="num">{stats.rule_rejects_row ?? 0}</td>
      </tr></tbody>
    </table>
    {#if stats.tip_state}<p class="muted">Чаевые: {stats.tip_state}</p>{/if}
    {#if stats.last_rule_reject}<p class="muted">Последний отказ по правилам канала: {stats.last_rule_reject}</p>{/if}
  {:else}
    <p class="nodata">Нет данных: состояние и статистику канала ведёт ядро по событиям адаптера — пока не отдаёт.</p>
  {/if}

  {#each defs as def (def.name)}
    <div class="setting-line">
      <code>{def.name}</code> <span class="muted">{def.description}</span>
      <SettingEditor {def} scope={{ kind: 'Channel', id: info.id }} only={def.kind === 'Choice' && def.choices.some((c) => methods.includes(c)) ? methods : null} />
      {#if def.name === 'channel.url' && foreign}<p class="err">Внимание: {foreign}</p>{/if}
    </div>
  {/each}

  {#if info.secret}
    {#if secret}<SecretRow item={secret} />
    {:else}<p class="err">Секрета {info.secret} нет в списке бэкенда (src/secrets/mod.rs, KNOWN).</p>{/if}
  {/if}
  <CheckConnection url={`/api/check/channel/${encodeURIComponent(venue)}/${encodeURIComponent(info.id)}`} />
</article>
