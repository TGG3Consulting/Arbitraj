# Сверка записи книг вторым узлом (решение 585 ч. 4, R2) — tools/arbitrum_record/books_cmp.py

- Узел 1: https://arb1.arbitrum.io/rpc, закреплённый блок 536006638, хеш 0x764a90806e2a64a8e3f931952789f81f0958dcd2626173aaac9d69cd99606142 (записи books.py, books_sim.py).
- Узел 2: https://arbitrum.drpc.org, «latest» блоков 536012466…536012533 (хеш 536012466: 0xe2d1826720a3ad48f0a50a3830efd3c9e2ca89773aafd3516d14a0dc0e45fb97); публичный узел хранит
  состояние только последних блоков — повтор на его голове; книги без изменений между блоками (ответы ниже).
- Вызовов сверено: 131, совпало: 131, разошлось: 0.

| вид | вызов | совпало |
|---|---|---|
| clober | eth_getCode ["0x24aC0938C010Fb520F1068e96d78E0458855111D", "0x1ff2cfee"] | да |
| clober | eth_call [{"to": "0xca4c669093572c5a23de04b848a7f706ecbdfac2", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xca4c669093572c5a23de04b848a7f706ecbdfac2", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x20079b5959a4c865d935d3abc6141978cfac525d", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x20079b5959a4c865d935d3abc6141978cfac525d", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x4943864b610c6731ad446798e325d0cace02e7ca", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x4943864b610c6731ad446798e325d0cace02e7ca", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xe02ecf4cc470df6922e6ec77ed28d47a277f42b0", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xe02ecf4cc470df6922e6ec77ed28d47a277f42b0", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xae53ed41b1cf0a7ac0bb45f2bf015bec70fda02f", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xae53ed41b1cf0a7ac0bb45f2bf015bec70fda02f", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xdbf2a416ffe3aa939340356be0a33fea233dd971", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xdbf2a416ffe3aa939340356be0a33fea233dd971", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xafb308e03bf6044bba34b990b05effed73fd61df", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xafb308e03bf6044bba34b990b05effed73fd61df", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xf7487fe772605277bf45ff093bf052ea1e429235", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xf7487fe772605277bf45ff093bf052ea1e429235", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x0cb1d238836de3dfc174ee87832fc96fb43971a4", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x0cb1d238836de3dfc174ee87832fc96fb43971a4", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x707b0341d089a107a103e1d9790753bc292b3527", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x707b0341d089a107a103e1d9790753bc292b3527", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x65638662a650d3663b61628f40c0e60b5ce35d33", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x65638662a650d3663b61628f40c0e60b5ce35d33", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xa344831e7b69b07abf2e6c2c5647c3a31017646b", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xa344831e7b69b07abf2e6c2c5647c3a31017646b", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x4e59ba59e929b78d1df37549c137e90e2d3c8eb4", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x4e59ba59e929b78d1df37549c137e90e2d3c8eb4", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x51932a8022c690a2b58c8adaa0f8f15b5dcdc33a", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x51932a8022c690a2b58c8adaa0f8f15b5dcdc33a", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x6dcd67ce2ff26837cf2f721f1a12e8b01dd91b8d", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x6dcd67ce2ff26837cf2f721f1a12e8b01dd91b8d", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xa61362e40bba7c3831729e445ed25a9bad1433f6", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xa61362e40bba7c3831729e445ed25a9bad1433f6", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x3b83a7679db14eddf0c0975fe378f7ec3e92a076", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x3b83a7679db14eddf0c0975fe378f7ec3e92a076", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xd349c1df8f5fc5c0f4dac7f56a4e331cb060e92b", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xd349c1df8f5fc5c0f4dac7f56a4e331cb060e92b", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x58e1afae888982cbd2a5e1462eb26312d2436540", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x58e1afae888982cbd2a5e1462eb26312d2436540", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x5a7f4fbccf53559683d3dc70dbd8ffd8cec489a1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x5a7f4fbccf53559683d3dc70dbd8ffd8cec489a1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x82472429b5774c1e228d5ffd6fdcc085db758188", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x82472429b5774c1e228d5ffd6fdcc085db758188", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xb2ff425aa2d7029c138b8dbfbe7fbbb558a9f59f", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xb2ff425aa2d7029c138b8dbfbe7fbbb558a9f59f", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x730726898c32bfc336c2784310f35a778dc086c6", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x730726898c32bfc336c2784310f35a778dc086c6", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x1ffbe48179d7a30cbe02b68138f7e751857a359c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x1ffbe48179d7a30cbe02b68138f7e751857a359c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x7afd109eac09d1cfdc760b41ad2fbf52520d88ee", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x7afd109eac09d1cfdc760b41ad2fbf52520d88ee", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x6a0cfb51d027b7c067361a33e583284f697d1ef8", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x6a0cfb51d027b7c067361a33e583284f697d1ef8", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xaa55d69a27b4b482acd4a7981629997b85b049e8", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xaa55d69a27b4b482acd4a7981629997b85b049e8", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x89f0541d282b950e05f8918dc8fa234961525f39", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x89f0541d282b950e05f8918dc8fa234961525f39", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x4fb165be8e4b00d5fc9f2847e11ddc08eae524ee", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x4fb165be8e4b00d5fc9f2847e11ddc08eae524ee", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xae7f29e8fc891ee269762bd76b6c82e327b4154f", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xae7f29e8fc891ee269762bd76b6c82e327b4154f", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x43a9dc6884263a17036c9ab8506fad5f7ed8b9f4", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x43a9dc6884263a17036c9ab8506fad5f7ed8b9f4", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x5bb4d49a7442987e72b30a7c61899905eafbca4c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x5bb4d49a7442987e72b30a7c61899905eafbca4c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x9bd830bb7e782d378ae13ec88ea81db389d4cf7c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x9bd830bb7e782d378ae13ec88ea81db389d4cf7c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xfeb983822fe7dc91c1063e991bd5d130e81560f1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xfeb983822fe7dc91c1063e991bd5d130e81560f1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xb5bf68c229d6569052e179d85e61340bb8687ba9", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xb5bf68c229d6569052e179d85e61340bb8687ba9", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xd9a4c7fbb32c66a3fe62c28aabb57c1f5a713ba1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xd9a4c7fbb32c66a3fe62c28aabb57c1f5a713ba1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x121df0771f72541c3e5462959f9b95b09d14a5d5", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x121df0771f72541c3e5462959f9b95b09d14a5d5", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x50a1e73a97bf3d0eb45f86a15d1d98f5b12456c9", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x50a1e73a97bf3d0eb45f86a15d1d98f5b12456c9", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xb49293b8037f7b2ab9b4f980b3be3902fbe3cd77", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xb49293b8037f7b2ab9b4f980b3be3902fbe3cd77", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x381ac79d80e071a267a4983d3f47fc00829d74e5", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x381ac79d80e071a267a4983d3f47fc00829d74e5", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x16c72dc7231b969b319cc6248fc4e77cbb1ee4e1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x16c72dc7231b969b319cc6248fc4e77cbb1ee4e1", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xc64f84dad92285ecfb6a3f6cf1d0250c47b408e9", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xc64f84dad92285ecfb6a3f6cf1d0250c47b408e9", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x3a84621f857ebdf9d6aca46010d02d59d6fa2e10", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x3a84621f857ebdf9d6aca46010d02d59d6fa2e10", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xf4be6f0a05ebc99dab8219a35f5e0c063570b788", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xf4be6f0a05ebc99dab8219a35f5e0c063570b788", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x81aefa62c4ef4041512b486b2b2986efae2390b2", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x81aefa62c4ef4041512b486b2b2986efae2390b2", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x60ee1b8b01c81c6acbca0e82dcde8e352e3df969", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x60ee1b8b01c81c6acbca0e82dcde8e352e3df969", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xf0f71661cc3e0fa8d41089c1559703d204e4000b", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xf0f71661cc3e0fa8d41089c1559703d204e4000b", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x64bc0623f146ee8f600cef42e7cbebbedfa8f3cd", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x64bc0623f146ee8f600cef42e7cbebbedfa8f3cd", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x98ccb5a1be99836dfb211cc3813e42ca5e43de5d", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x98ccb5a1be99836dfb211cc3813e42ca5e43de5d", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xdbe634af4c1d3365583e6ce48ef38ae3fd7b5d2e", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xdbe634af4c1d3365583e6ce48ef38ae3fd7b5d2e", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x108d700ee2b6b3a018cdd39decffc7d28ce972a3", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x108d700ee2b6b3a018cdd39decffc7d28ce972a3", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x535dd3474177357f12809f1b82fdef74b32a3b09", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0x535dd3474177357f12809f1b82fdef74b32a3b09", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xbb5783ed1b7af9315e3005998320887bee64595c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xbb5783ed1b7af9315e3005998320887bee64595c", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xfaf91758726ec306f8077ded9aaaddc3a4832d98", "input": "0xd20e22110000000000000000 | да |
| clober | eth_call [{"to": "0xfaf91758726ec306f8077ded9aaaddc3a4832d98", "input": "0xd20e22110000000000000000 | да |
| lighter | eth_getCode ["0x35642792abc96fa1e9ffe5f2f62a539bb80a8af4", "0x1ff2cfee"] | да |
| lighter | eth_getCode ["0x033c00fd922af40b6683fe5371380831a5b81d57", "0x1ff2cfee"] | да |
| lighter | eth_call [{"to": "0x033c00fd922af40b6683fe5371380831a5b81d57", "input": "0x8789aac30000000000000000 | да |
| lighter | eth_call [{"to": "0x033c00fd922af40b6683fe5371380831a5b81d57", "input": "0x8789aac30000000000000000 | да |
| lighter | eth_call [{"to": "0x033c00fd922af40b6683fe5371380831a5b81d57", "input": "0x8789aac30000000000000000 | да |
| lighter | eth_call [{"to": "0x033c00fd922af40b6683fe5371380831a5b81d57", "input": "0x8789aac30000000000000000 | да |
| mangrove | eth_getCode ["0x109d9CDFA4aC534354873EF634EF63C235F93f61", "0x1ff2cfee"] | да |
| mangrove | eth_getCode ["0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "0x1ff2cfee"] | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
| mangrove | eth_call [{"to": "0x7E108d7C9CADb03E026075Bf242aC2353d0D1875", "input": "0x79bfb7e10000000000000000 | да |
