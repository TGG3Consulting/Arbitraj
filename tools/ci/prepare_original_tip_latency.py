"""Install only the loopback probe and compatible test fixture in a pristine release checkout."""
import pathlib
import subprocess
import sys

original = pathlib.Path(sys.argv[1]).resolve()
source = pathlib.Path(__file__).resolve().parents[2]
reference = "6c5af320666c630cdced83b21662af222de005e5"
sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=original, text=True).strip()
if sha != reference:
    raise RuntimeError(f"expected {reference}, got {sha}")


def replace(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"unexpected fixture or historical source shape at {old[:80]!r}")
    return text.replace(old, new)


def section(text, start, end, new):
    if text.count(start) != 1 or text.count(end) != 1:
        raise ValueError(f"fixture drift at {start!r} or {end!r}")
    left = text.index(start)
    right = text.index(end, left)
    return text[:left] + new + text[right:]


ex = pathlib.Path("src/venues/bsc_dex/exec")
transport = original / "src/venues/bsc_dex/send/mod.rs"
s = transport.read_text()
s = replace(s, "async fn attempt(", """#[cfg(test)]
tokio::task_local! { pub(crate) static MEASURE_POSTS: std::sync::Mutex<Vec<(&'static str, chrono::DateTime<chrono::Utc>)>>; }
async fn attempt(""")
marker = "    let result = r.send(ctx, txs, max_block, terms, &mut started_at).await;"
s = replace(s, marker, marker + """
    #[cfg(test)]
    if let Some(stamp) = started_at {
        let _ = MEASURE_POSTS.try_with(|m| m.lock().unwrap().push((r.ch.id, stamp)));
    }""")
transport.write_text(s)
with (original / ex / "mod.rs").open("a") as f:
    f.write("\n#[cfg(test)] mod variant_send;\n")
(original / ex / "variant_send.rs").write_text("""
use alloy::{signers::local::PrivateKeySigner,sol,sol_types::SolCall};
use alloy_primitives::{Address,Bytes,U256};
use crate::venues::bsc_dex::{ctx::Ctx,send::{self,ready::Ready}};
sol! { function executeWithTip(bytes swapCall,address recipient,uint256 tipWei) external payable returns(uint256 received); }
#[path="variant_send_tests.rs"] mod tests;
""")

# Use identical stub servers, channel settings, signer's key, archive calldata, head publisher,
# stats and transaction assertions. Remove only dependencies on features absent in this SHA.
test = (source / ex / "variant_send_tests.rs").read_text()
test = replace(test, "    gateway::tip_budget::{self, ProfitBudget},\n", "")
test = section(test, "        if ch.tips {", "        ready.push", """        if ch.tips {
            set(&ctx, scope.clone(), "channel.tip_enabled", json!(false)).await;
        }
""")
test = section(test, '#[tokio::test(flavor = "multi_thread"', '#[path = "variant_send_replay_tests.rs"]', "")
(original / ex / "variant_send_tests.rs").write_text(test)
test = (source / ex / "variant_send_replay_tests.rs").read_text()
test = section(test, "    exec::{", "    wallet::nonce", "    exec::txs,\n")
test = section(test, '        "eth_getCode" =>', '        // Root is sent', "")
test = section(test, "        blox: serde_json", "        wallet: key.address(),", "        blox: Value::Null,\n")
test = section(test, "    ctx.settings\n        .accounts()", "    let env = txs::Env", "")
test = replace(test, "for i in 0..2 * rounds", "for i in 0..rounds")
test = replace(test, "let paid = i % 2 == 1;", "let paid = false;")
test = section(test, "        let budget = ProfitBudget", "        // Start immediately", "")
test = section(test, "                let res = tip_budget::scope(", "                (res, send::", "                let res = send.await;\n")
test = replace(test, 'if paid { "matrix" } else { "baseline" }', '"original-6c5af3206"')
test = replace(test, '"channel-tip-end-to-end.json"', '"channel-tip-original.json"')
(original / ex / "variant_send_replay_tests.rs").write_text(test)
