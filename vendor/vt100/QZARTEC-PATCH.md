# Qzartec Terminal vt100 patch

Upstream: vt1000.18.1, https://github.com/doy/vt100-rust,
revision fb0f54ec7222f4805f33cd3ca530229e0a0fe6ad.
Original registry archive checksum:
eb05cdd19ae8707bf6a0a269972c07e6358103a7079faec749dec318a5b3dc23.
`UPSTREAM-FILES.sha256` records copied files before modifications.
The original MIT LICENSE and copyright are retained; this does not relicense
Qzartec Terminal's own application code.

Primary-grid resize repacks retained logical rows from cells, not raw ANSI
transcripts. Explicit spaces, styled blanks, combining contents and wide pairs
are retained. Implicit edge padding is not text. Live/saved cursor and history
viewport anchors map by logical cell offsets. Only the configured existing
history capacity may evict oldest rows. History padding preserves soft wraps.

When primary cursor/tail cannot fit, or a wide pair cannot fit one column,
resize is refused: current cells, cursors, history AND dimensions remain intact.
Further writes continue on that actual grid. There is no destructive projected
layout, retained backup, raw transcript or later stale restoration. Screen and
WrappedScreen keep both primary/alternate dimensions coherent at the accepted
actual size; alternate uses fixed-grid policy only for accepted dimensions.
`Screen::resize_status()` exposes requested/actual/refused values. The older
`resize_reflow_fallback()` getter is a compatibility alias for refusal.

The caller must paint and send PTY dimensions using ACTUAL size, not request.
Qzartec Terminal performs parser-first planning and screen rollback on failed
Control enqueue. A smaller UI viewport must scroll the retained larger canvas;
its notice must explain preserved dimensions. Search uses actual grid dimensions
and emits one viewport-scroll request per navigation action.

This explicit lossless refusal policy differs from always accepting a resize.
One-column cases are parser-level defensive tests; product UI clamps10–400cols.
No complete acceptance is claimed until integrated transport/render/native tests
execute on the final tree. Earlier bounded-backup prototype is fully removed.

Pure tests in `src/reflow_tests.rs` are included through the application's
terminal_search module. Prefer that existing locked application graph, not
standalone upstream package dev-dependencies (nix/quickcheck/rand/etc), which
were not newly added or audited. Public Parser::set_size signature, normal
dependencies and features remain unchanged; ResizeStatus is an additive API.

The primary history capacity setter changes retention in place. It preserves
unbounded history accounting, clamps only the historical viewport offset when
older rows are evicted, and never reconstructs the parser. Zero retention clears
only retained history, not live cells. Changing it while alternate screen is
active leaves that screen intact. Application regressions cover already-parsed
startup output and a partial CSI continued after configuration.

`Screen::history_position()` exposes the primary grid's existing unbounded
row count. BATAT uses it as the first live row's coordinate when extending a
selection across retained scrollback. Active alternate screens have no history.
