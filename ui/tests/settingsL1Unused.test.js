// Решение 585: счётчик «не задано» экрана «Настройки» не считает настройки L1_UNUSED, когда все площадки с dex.gas_mode —
// eip1559_l1. Список и режимы газа — из кода и справочника (src/settings/catalog/send.rs, src/settings/evm_profiles.rs,
// config/first_run.toml), не из теста. node:test.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {groupStats, filterSettings, notNeeded} from '../src/lib/settingsGroups.js';

const read=path=>readFileSync(new URL(path,import.meta.url),'utf8');
const send=read('../../src/settings/catalog/send.rs');
const l1Unused=[...send.split('pub const L1_UNUSED')[1].split('];')[0].matchAll(/"([^"]+)"/g)].map(m=>m[1]);
const modes=Object.fromEntries([...read('../../src/settings/evm_profiles.rs')
  .matchAll(/venue: "([^"]+)",[\s\S]*?gas_mode: "([^"]+)"/g)].map(m=>[m[1],m[2]]));
const bsc=read('../../config/first_run.toml').match(/name = "dex\.gas_mode"[\s\S]*?value = "([^"]+)"[\s\S]*?id = "bsc_dex"/)[1];
const schema={l1_unused:l1Unused,settings:[...l1Unused,'send.drop_wait_ms'].map(name=>({name,group:'Отправка',description:''}))};
const at=(...venues)=>Object.fromEntries(venues.map(v=>[`dex.gas_mode|Venue|${v}`,v==='bsc_dex'?bsc:modes[v]]));

test('только Arbitrum: пять настроек L1_UNUSED не «не задано», остальные — как раньше', () => {
  assert.equal(l1Unused.length,5);
  assert.equal(modes.arb_dex,'eip1559_l1');
  assert.deepEqual(groupStats(schema,at('arb_dex')),[{group:'Отправка',total:6,unset:1}]);
  const shown=filterSettings(schema,at('arb_dex'),{text:'',onlyUnset:true,group:''});
  assert.deepEqual(shown.flatMap(([,defs])=>defs.map(d=>d.name)),['send.drop_wait_ms']);
});

test('BSC, Base, Ethereum рядом или без Arbitrum — счёт прежний', () => {
  assert.equal(bsc,'legacy');
  for (const venues of [['bsc_dex'],['base_dex'],['eth_dex'],['arb_dex','bsc_dex'],['arb_dex','base_dex'],[]]) {
    assert.deepEqual(groupStats(schema,at(...venues)),[{group:'Отправка',total:6,unset:6}],venues.join(','));
  }
  assert.equal(notNeeded({name:'send.drop_wait_ms',optional:true},schema,{}),true);
});
