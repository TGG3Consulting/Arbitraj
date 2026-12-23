# Сцены книг (решение 585 ч. 4, R2) — tools/arbitrum_record/books_scene.py

Узел 1: https://arbitrum-one-rpc.publicnode.com. Узел 2: https://arbitrum.drpc.org. Каждый запрос — обоим узлам подряд на одном блоке; «совпало» — весь ответ
(статус, данные и газ каждого вызова). Заявки мейкера стоят только внутри eth_simulateV1.

| сцена | вход | сумма | блок | хеш | узлы совпали | обмен |
|---|---|---|---|---|---|---|
| clober_v11 | 0xaf88d0 | 1 | 536032827 | 0x0ec99a51ec | да | 0x0 execution reverted: output |
| clober_v11 | 0xaf88d0 | 33377823 | 536032832 | 0x3ab6f0ab23 | да | 0x1  |
| clober_v11 | 0xaf88d0 | 100133469 | 536032835 | 0x839077d9cc | да | 0x1  |
| clober_v11 | 0xaf88d0 | 225170969 | 536032839 | 0xc7f1d8d41f | да | 0x1  |
| clober_v11 | 0xaf88d0 | 1260835419 | 536032842 | 0x44db065a79 | да | 0x1  |
| clober_v11 | 0xfd086b | 1 | 536032846 | 0x3e579afb70 | да | 0x0 execution reverted: output |
| clober_v11 | 0xfd086b | 30003004 | 536032853 | 0x64e95ace0f | да | 0x1  |
| clober_v11 | 0xfd086b | 90009012 | 536032861 | 0x9d09a867d4 | да | 0x1  |
| clober_v11 | 0xfd086b | 256742372 | 536032865 | 0x653bc492bd | да | 0x1  |
| clober_v11 | 0xfd086b | 1390535316 | 536032880 | 0x59e10de6ac | да | 0x1  |
| clober_v10 | 0xff970a | 1 | 536032917 | 0x2741ff8ec8 | да | 0x1  |
| clober_v10 | 0xff970a | 123795400 | 536032937 | 0x78cf2ce87c | да | 0x1  |
| clober_v10 | 0xff970a | 371386200 | 536032940 | 0x7af1fd8468 | да | 0x1  |
| clober_v10 | 0xff970a | 3388648164 | 536032944 | 0xb099c37c6a | да | 0x1  |
| clober_v10 | 0xff970a | 23770846665 | 536032948 | 0xdc70c78ff3 | да | 0x1  |
| clober_v10 | 0x82af49 | 1 | 536032951 | 0x5132a72300 | да | 0x0 execution reverted: output |
| clober_v10 | 0x82af49 | 27812774282849786 | 536032959 | 0x3d2d60a58b | да | 0x1  |
| clober_v10 | 0x82af49 | 83438322848549359 | 536032962 | 0xdf6dfa1cad | да | 0x1  |
| clober_v10 | 0x82af49 | 250481833665343009 | 536032966 | 0xb04ab14ca4 | да | 0x1  |
| clober_v10 | 0x82af49 | 1330920219003945078 | 536032970 | 0x23fc105759 | да | 0x1  |
| mangrove | 0xaf88d0 | 1 | 536032976 | 0xe5ea5d27c3 | да | 0x1  |
| mangrove | 0xaf88d0 | 99993477 | 536032980 | 0xd3465e9589 | да | 0x1  |
| mangrove | 0xaf88d0 | 299980431 | 536032984 | 0x0802ae271c | да | 0x1  |
| mangrove | 0xaf88d0 | 1050456632 | 536032988 | 0xc225e11b14 | да | 0x1  |
| mangrove | 0xaf88d0 | 23504505456 | 536032993 | 0x155178dfe6 | да | 0x1  |
| mangrove | 0x82af49 | 1 | 536032996 | 0x10b53c89d5 | да | 0x0 execution reverted: output |
| mangrove | 0x82af49 | 22319434950610144 | 536033000 | 0xa906eaf4f0 | да | 0x1  |
| mangrove | 0x82af49 | 66958304851830433 | 536033003 | 0x313008175f | да | 0x1  |
| mangrove | 0x82af49 | 217765212673190689 | 536033007 | 0xfb3bb7c20e | да | 0x1  |
| mangrove | 0x82af49 | 1156439770615229007 | 536033011 | 0xf7a3165e0c | да | 0x1  |
| lighter | 0xff970a | 299999 | 536033022 | 0x59715f68ba | да | 0x0 execution reverted: plan |
| lighter | 0xff970a | 100000000 | 536033025 | 0x0f09cb7a57 | да | 0x1  |
| lighter | 0xff970a | 300000000 | 536033029 | 0x49f03006d4 | да | 0x1  |
| lighter | 0xff970a | 2157922500 | 536033031 | 0x7d0abd3713 | да | 0x1  |
| lighter | 0xff970a | 12413535000 | 536033035 | 0xdf368b6ebe | да | 0x1  |
| lighter | 0x82af49 | 99999999999999 | 536033038 | 0xfd2644aab5 | да | 0x0 execution reverted: lot |
| lighter | 0x82af49 | 23333333333333333 | 536033042 | 0xf9cfc6a2f8 | да | 0x1  |
| lighter | 0x82af49 | 70000000000000000 | 536033046 | 0x9d893f3fbc | да | 0x1  |
| lighter | 0x82af49 | 320050000000000000 | 536033049 | 0x936a13c6b0 | да | 0x1  |
| lighter | 0x82af49 | 1710300000000000000 | 536033052 | 0x83f922bf4c | да | 0x1  |
