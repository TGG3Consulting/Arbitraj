"""Adapt the existing loopback txs replay for a like-for-like direct-router benchmark.
Runs only in disposable CI checkouts; no production path is replaced."""
import gzip
import json
import pathlib
import shutil
import subprocess
import sys

root = pathlib.Path(sys.argv[1]).resolve()
mode = sys.argv[2]
if mode not in {"candidate", "baseline"}:
    raise ValueError(mode)
sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
if mode == "baseline" and sha != "49fd726517187977e03b3f14894f1320485ed341":
    raise ValueError(f"unexpected baseline {sha}")
source = pathlib.Path(__file__).resolve().parents[2]
ex = root / "src/venues/bsc_dex/exec"
fixtures = root / "tests/data/bsc_ur_tip"
fixtures.mkdir(exist_ok=True)
for name in ("swap-prestate.json.gz", "beldex-call.json", "mnsry-sell-call.json", "latency-inputs.json"):
    shutil.copyfile(source / "tests/data/bsc_ur_tip" / name, fixtures / name)
captured = json.loads(gzip.decompress((fixtures / "swap-prestate.json.gz").read_bytes()))
code = captured["code"]["475a0fac42fef6f5939a066498de529e7b79906eccfbb147ace899c8d21a898b"]
(fixtures / "latency-router-code.txt").write_text(code)
path = ex / "variant_send_replay_tests.rs"
test = path.read_text()


def one(old, new):
    """Refuse an unrecognised source layout rather than measuring a different path."""
    global test
    if test.count(old) != 1:
        raise ValueError(f"layout differs at {old[:70]}")
    test = test.replace(old, new)


def span(start, end, new):
    """Replace only the marked test fixture code."""
    global test
    if test.count(start) != 1 or test.count(end) != 1:
        raise ValueError(f"ambiguous fixture range {start[:50]}")
    a = test.index(start)
    b = test.index(end, a)
    test = test[:a] + new + test[b:]


one("use super::*;", """use super::*;
use crate::venues::bsc_dex::exec::{plan, swap_send, ur::IUniversalRouter};
use alloy::sol_types::SolValue;
fn sample_base() -> U256 {
    if std::env::var("UR_CASE").unwrap() == "buy" { U256::ZERO }
    else { U256::from_str_radix("801162935492134156064", 10).unwrap() }
}""")
one('"eth_chainId" =>', '''"eth_simulateV1" => {
            assert_eq!(p["blockStateCalls"][0]["calls"].as_array().unwrap().len(), 1);
            json!([{"calls":[{"status":"0x1","gasUsed":"0x3ef30","returnData":"0x","logs":[]}]}])
        }
        "eth_call" => {
            assert!(p["data"].as_str().or_else(||p["input"].as_str()).unwrap().starts_with("0x70a08231"));
            json!(format!("0x{:064x}",sample_base()))
        }
        "eth_chainId" =>''')
one("if target == n.executor {", """if format!("{target:#x}") == "0xd9c500dff816a1da21a48a732d3498bf09dc9aeb" {
                json!(include_str!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/data/bsc_ur_tip/latency-router-code.txt")))
            } else if target == n.executor {""")
one("let (ctx, ready, witnesses) = setup().await;", """let (ctx, all, all_posts) = setup().await;
    let mut ready = vec![];
    let mut witnesses = vec![];
    let all_channels = std::env::var("UR_CHANNELS").is_ok_and(|v| v == "all");
    for (r,w) in all.into_iter().zip(all_posts) {
        let id = r.ch.id;
        if all_channels || matches!(id,"club48"|"jetbuilder"|"blockrazor") {
            if r.ch.tips && id != "club48" { set(&ctx,Scope::Channel(id.into()),"channel.tip_matrix_enabled",json!(false)).await; }
            ready.push(r); witnesses.push(w);
        } else { set(&ctx,Scope::Channel(id.into()),"channel.enabled",json!(false)).await; }
    }
    let buy = std::env::var("UR_CASE").unwrap() == "buy";
    let fixture: Value = serde_json::from_str(if buy {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/data/bsc_ur_tip/beldex-call.json"))
    } else {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/data/bsc_ur_tip/mnsry-sell-call.json"))
    }).unwrap();""")
one('("dex.quoter_check_s", json!(300)),','''("dex.quoter_check_s", json!(300)),
        ("transfer.max_time_s",json!(120)), ("dex.inflow_wait_notify_s",json!(5)),''')
one('channel_payment(&Scope::Channel("jetbuilder".into()))','channel_payment(&Scope::Channel("club48".into()))')
one('let nonces = Nonces::default();', '''let nonces = Nonces::default();
    let ur: Address = serde_json::from_value(fixture["to"].clone()).unwrap();
    let bytes:Bytes=fixture["input"].as_str().unwrap()
        .replace(fixture["from"].as_str().unwrap().trim_start_matches("0x"),&alloy_primitives::hex::encode(key.address()))
        .parse().unwrap();
    let original=IUniversalRouter::executeCall::abi_decode(&bytes).unwrap();
    let (_, _, _, first_path, _) = <(Address,U256,U256,Bytes,bool)>::abi_decode_params(&original.inputs[0]).unwrap();
    let token_in = Address::from_slice(&first_path[..20]);
    let (_, out, floor)=<(Address,Address,U256)>::abi_decode_params(original.inputs.last().unwrap()).unwrap();
    let steps:Vec<_>=original.commands.iter().copied().zip(original.inputs.iter().cloned()).take(original.inputs.len()-1).collect();
    let plan=plan::Plan::new(&ctx,(vec![],ur,key.address()),out,steps,floor-sample_base(),original.deadline).unwrap();
    assert_eq!(plan.data(sample_base()),bytes);''')
one("side: Side::Sell,", "side: if buy {Side::Buy} else {Side::Sell},")
one("    let plan=plan::Plan::new", """    let inputs:Vec<Value>=serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/data/bsc_ur_tip/latency-inputs.json"))).unwrap();
    let input=inputs.iter().find(|x|x["hash"]==fixture["hash"]).unwrap();
    let dec=|name:&str| input[name].as_str().unwrap().parse::<Decimal>().unwrap();
    let wallet_input=U256::from_str_radix(input["walletInputUnits"].as_str().unwrap(),10).unwrap();
    let expected_output=dec("expectedForTiming");
    let asset_decimals=input["decimals"].as_u64().unwrap() as u8;
    let plan=plan::Plan::new""")
one("            qty: Decimal::ONE,", '            qty: dec("requestQty"),')
one('("dex.gas_ticker", json!("BNB")),', '("dex.gas_ticker", json!("BNB")), ("venue.quote_asset",json!("USDT")),')
one("            profit_usdt: Decimal::from(15),", '            profit_usdt: dec("entryForecast"),')
one("            min_usdt: Decimal::ONE,", "            min_usdt: Decimal::new(1,2),")
one("            planned_gross: None,", """            planned_gross: Some(if buy {
                crate::gateway::tip_budget::Gross::Buy {cost:dec("initialGross"),min_pct:Decimal::ZERO}
            } else { crate::gateway::tip_budget::Gross::Sell {proceeds:dec("initialGross")} }),""")
one("executor: Some(executor),", "tokens: Some((token_in,out)), decs: Some((asset_decimals,18)), executor: None,")
one("contract: Some(executor),", "contract: Some(if buy {out} else {token_in}),")
one("let start = Utc::now();", """let guard=env.inflows.swap(&ctx,out,&|_|{}).await.unwrap();
        let start = Utc::now();""")
call = "swap_send::send_swap(&env,&slot,plan.clone(),guard)"
if mode == "candidate":
    call = """async {
        let final_budget=swap_send::router_budget(&ctx,&req,(asset_decimals,18),
            || Some(wallet_input), || Some(expected_output));
        assert_eq!(final_budget.is_some(),paid);
        swap_send::send_swap(&env,&slot,plan.clone(),guard,(&req,&parse),final_budget).await
    }"""
# Measure the same real preflight and final-to-POST intervals for both builds.
work = """async {
        let at = env.heads.latest().unwrap().number;
        let result = crate::venues::bsc_dex::exec::precheck_sim::run(&ctx,&plan,at.into(),None).await.unwrap();
        assert!(result[0].ok());
        send::benchmark_phase("phase.final_admission");
        CALL.await
    }""".replace("CALL", call)
call = ("crate::venues::bsc_dex::exec::direct_claim::scope(&env,&slot,&req,||parse.clone(), Box::pin(" + work + "))"
        if mode == "candidate" else work)
one("        for (id, t) in times {", """        let final_at = marks["phase.final_admission"];
        for (id, t) in times {
            phase_samples.entry((if paid { "matrix_final_to_post" } else { "bare_final_to_post" }, id))
                .or_default().push((t - final_at).num_microseconds().unwrap());""")
span("                let send = txs::send(", "                (res, send::MEASURE_POSTS",
     f"                let res = tip_budget::scope(paid.then_some(budget),{call}).await;\n")
one('"eth_chainId"\n                    | "eth_blockNumber"', '"eth_call" | "eth_simulateV1" | "eth_chainId"\n                    | "eth_blockNumber"')
span('            if paid && r.ch.tips {', '        assert!(done.chain.tip_bnb.is_none());',
     ('            if paid && r.ch.id == "club48" {\n'
      '                assert!(tx.value() > U256::ZERO); assert_ne!(tx.input(), &bytes);\n'
      '            } else { assert_eq!(tx.input(), &bytes); assert_eq!(tx.value(), U256::ZERO); }\n'
      if mode == "candidate" else '            assert_eq!(tx.input(), &bytes); assert_eq!(tx.value(), U256::ZERO);\n') + '        }\n')
path.write_text(test)
