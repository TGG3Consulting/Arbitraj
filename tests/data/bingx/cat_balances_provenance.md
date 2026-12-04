# CAT Spot and Funding, 2026-12-04 UTC

- `cat_funding_data_2026-12-04.json` is the exact signed Funding response's `data` body recovered from the old parser's diagnostic in `outputs/evaa-stuck-2026-12-04/balances.json`, observed at 02:38:39 UTC. It has no account IDs, credentials, or response signature.
- `cat_spot_data_2026-12-04.json` is the single CAT row observed on Spot at 21:28:05 UTC on 03.12 (00:28:05 MSK on 04.12), projected back into the documented `data.balances` format from `outputs/cat-2026-12-04/balances-cat-summary.json`. The original signed Spot body was not retained by this archive. These are post-incident observations and cannot prove who owned the earlier fill.
- `cat_funding_empty_live.json` is the exact empty Funding `data` object returned in the live balance diagnostic through read-only GET `/api/balances/bingx` on 2026-12-04 UTC.
- `cat_spot_live_2026-12-04.json` is the CAT row read through the live bot's authenticated REST balance panel at 21:08:22 UTC (00:08:22 MSK on 05.12). It is a projection to the documented Spot shape; the panel did not retain the wire body.
- `cat_spot_at_funding_capture.json` represents the CAT-only projection of Spot from `outputs/evaa-stuck-2026-12-04/balances.json` at 02:38:39 UTC, contemporaneous with the nonempty Funding capture. No CAT row was present. Other coins are outside this capture's scope.
