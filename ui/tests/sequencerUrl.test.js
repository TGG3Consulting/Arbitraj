// Решение 670: предупреждение о чужом узле — только у каналов Base и Arbitrum. Адреса сверяются с кодом и документами репозитория. node:test.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {SEQUENCERS,sequencerWarning} from '../src/lib/sequencerUrl.js';

const read=path=>readFileSync(new URL(path,import.meta.url),'utf8');

test('адреса и id каналов — из кода', () => {
  assert.ok(read('../../docs/BASE_ETHEREUM_SETTINGS.md').includes(SEQUENCERS.base_public));
  assert.ok(read('../../src/venues/bsc_dex/send/sequencer.rs').includes(SEQUENCERS.sequencer));
  assert.ok(read('../../src/venues/bsc_dex/send/public.rs').includes('"base_public"'));
  assert.ok(read('../../src/venues/bsc_dex/send/sequencer.rs').includes('"sequencer"'));
});

test('чужой узел — предупреждение, официальный или пусто — нет', () => {
  for (const [id,own] of Object.entries(SEQUENCERS)) {
    for (const ok of [own,`${own}/`,'',null,undefined]) assert.equal(sequencerWarning(id,ok),'',`${id} ${ok}`);
    assert.match(sequencerWarning(id,'https://rpc.example.org'),/не официальный секвенсор/);
  }
  assert.equal(sequencerWarning('ethereum_public','https://rpc.example.org'),'');
  assert.equal(sequencerWarning('public','https://rpc.example.org'),'');
});
