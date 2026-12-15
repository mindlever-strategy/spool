# Clipboard HTML fixtures

Each `<name>.html` file holds raw clipboard bytes in the Windows CF_HTML format (header with byte offsets plus the `<!--StartFragment-->` markers). `<name>.md` holds the exact Markdown that `extract_fragment` followed by `html_to_markdown` must produce. The test is `markdown::fixtures` in `src/markdown/fixtures.rs`.

These fixtures were written by hand from the semantic structure each tool puts on the clipboard. They are not real captures. Real clipboard HTML copied from ChatGPT, Claude, Gemini, Perplexity, Copilot and a browser should replace or extend them by hand.

The files are stored byte for byte (`.gitattributes` turns off line-ending conversion) because the CF_HTML header holds byte offsets.

To regenerate the `.md` files after an intended converter change, run `RECALLOS_BLESS_FIXTURES=1 cargo test --lib clipboard_html_fixtures`. Then review every changed file before committing.
