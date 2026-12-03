"""Install only test code in an isolated release checkout."""
import pathlib
import os
import shutil
import sys
source = pathlib.Path(sys.argv[1]).resolve()
harness = pathlib.Path(__file__).resolve().parents[2]
dex = source / "src/venues/bsc_dex"
mod = dex / "mod.rs"
if not (dex / "settings_epoch.rs").exists():
    helper = (harness / "src/venues/bsc_dex/settings_epoch_tests.rs").read_text()
    imports = helper[helper.index("use tokio::sync"):helper.index("use super::super::pools::verify")]
    body = helper[helper.index("pub(crate) async fn ctx("):helper.index("/// Что делает: сдвигает")]
    (dex / "dec3_test_context.rs").write_text(imports + body)
    with mod.open("a") as f:
        f.write('\n#[cfg(test)] mod settings_epoch { pub(crate) mod tests { include!("dec3_test_context.rs"); } }\n')
shutil.copyfile(harness / "tools/ci/dec3_virtual_route.json", dex / "dec3_virtual_route.json")
if os.environ.get("ARB_CI_BOXED") == "yes":
    # CI counterfactual. Both wrappers still run their normal task-local context and body.
    path = dex / "venue.rs"
    body = path.read_text()
    for old in ("self.trade_logs(req)", "exec::settlement_swap::trade(&self.p, req.clone(), quote)"):
        assert body.count(old) == 1
        body = body.replace(old, f"Box::pin({old})")
    path.write_text(body)
shutil.copyfile(harness / "tools/ci/dec3_settlement_stack.rs", dex / "dec3_settlement_stack.rs")
with mod.open("a") as f:
    f.write("\n#[cfg(test)] mod dec3_settlement_stack;\n")
