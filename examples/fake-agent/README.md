# Fake agent scripts

The fake agent (`concede run --fake <script>`, and the app's default when Claude Code isn't
installed) plays a script instead of calling a model, and really makes the script's edits in
the run's folder. The map, heat and run commit then behave as they would for a real agent,
and it costs no tokens.

A script uses the format `concede run` saves in `.concede/runs/`: Claude Code's
`stream-json` output, one event per line. Paths are relative to the repository. While the
script plays:

- the init line's `cwd` becomes the run's folder;
- relative paths in tool calls become absolute;
- `Write`, `Edit` and `MultiEdit` are applied when their line goes out;
- an edit that can't be applied is reported in its `tool_result`;
- nothing is written outside the run's folder.

Assistant turns are paced 800 ms apart (`--pace <ms>`, or `$CONCEDE_FAKE_PACE`).

- `eshop-stock.jsonl`: adds a stock count to eShopOnWeb's `CatalogItem` and a new
  `OutOfStockException` (set up eShopOnWeb with `examples/setup-eshop.sh`). Its `old_string`s
  must match the pinned eShopOnWeb commit.
