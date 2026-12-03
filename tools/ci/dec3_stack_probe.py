"""Apply an isolated Tokio-worker wrapper around the pinned release's archived-call test."""
import pathlib
import subprocess
import sys

source = pathlib.Path(sys.argv[1]).resolve()
harness = pathlib.Path(__file__).resolve().parents[2]
sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=source, text=True).strip()
previous = {"e35c9c95eff6156398e8b0a71b6607d936ac1145",
            "6c5af320666c630cdced83b21662af222de005e5"}
if sha in previous:
    # The recorded calldata, relay witnesses, signing and mocked node come from this harness.
    original = (harness / "tools/ci/prepare_original_tip_latency.py").read_text()
    original = original.replace('reference = "6c5af320666c630cdced83b21662af222de005e5"',
                                f'reference = "{sha}"')
    exec(compile(original, "<prepare_original_tip_latency>", "exec"),
         {"__file__": str(harness / "tools/ci/prepare_original_tip_latency.py")})
elif sha != "6c6002bc7a5b3531aea439bcb34027d66a1fdd48":
    raise ValueError(f"unexpected release {sha}")

path = source / "src/venues/bsc_dex/exec/variant_send_replay_tests.rs"
body = path.read_text()
old = '''#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn final_admission_to_channel_post() {'''
new = '''#[test]
fn final_admission_to_channel_post() {
    let mib: usize = std::env::var("ARB_WORKER_MIB").unwrap().parse().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .thread_name("dec3-probe")
        .thread_stack_size(mib * 1024 * 1024)
        .build()
        .unwrap();
    rt.block_on(async {
        tokio::spawn(async move {
            assert_eq!(std::thread::current().name(), Some("dec3-probe"));
            eprintln!("probe_worker=dec3-probe requested_stack_mib={mib}");
            recorded_replay().await;
        }).await.unwrap();
    });
}
async fn recorded_replay() {'''
assert body.count(old) == 1
if sha == "6c6002bc7a5b3531aea439bcb34027d66a1fdd48":
    marker = "tip_variants::with_trade(&req, &parse, Box::pin(send))"
    assert body.count(marker) == 1
    body = body.replace(marker, "tip_variants::with_trade(&req, &parse, send)")
if not (source / "src/venues/bsc_dex/settings_epoch.rs").exists():
    script = harness / "tools/ci/dec3_settlement_probe.py"
    exec(compile(script.read_text(), str(script), "exec"), {"__file__": str(script)})
path.write_text(body.replace(old, new))

