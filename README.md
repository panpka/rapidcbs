# RapidCBS

English | [한국어](README.ko.md)

Extremely fast RisuAI CBS (Curly Braced Syntax) template engine written in Rust.

## Usage

Add the crate to your `Cargo.toml`:

```sh
cargo add pka-rapidcbs
```

Render a template with `rcbs::render`:

```rust
use rcbs::{CharContext, Context, JsStr, Options, UserContext, render};

fn main() -> rcbs::Result<()> {
	let mut ctx = Context {
		user: UserContext { name: "Alice".into(), ..Default::default() },
		char: CharContext { name: "Bob".into(), ..Default::default() },
		..Default::default()
	};
	let src = JsStr::from_utf8("Hello {{user}}, I'm {{char}}!");
	let out = render(&src, &Options::default(), &mut ctx)?;
	assert_eq!(out.to_string_lossy(), "Hello Alice, I'm Bob!");
	Ok(())
}
```

## Features

- **Compatibility modes**: Switch between clean default mode (`CompatFlags::PANPKA`) and bug-for-bug `risuChatParser` compatibility (`CompatFlags::COMPAT`), or combine individual flags (see [Compatibility Flags](#compatibility-flags)).
- **JS-compatible behavior**: `JsStr` / `JsString` preserve UTF-16 code units (including unpaired surrogates) via CESU-8, with JS-compatible number formatting and JSON array/object operations.
- **Execution limits**: `Budget { depth, alloc }` bounds recursion depth and output growth.

## Benchmarks

Measured with `cargo xtask bench` against the original `risuChatParser` (Node.js v26.14.0) using `CompatFlags::COMPAT` on an AMD Ryzen 5 9600X (Linux x86_64, `rustc 1.100.0`, `--release`). Each corpus in `xtask/corpus/` is scaled to ~2M tokens; values are the median of 10 batched samples after warm-up:

| Template    |    `rcbs` | `risuChatParser` |  Speedup |
| ----------- | --------: | ---------------: | -------: |
| `json`      |  13.49 ms |        305.47 ms |   22.64x |
| `plain95`   |   1.72 ms |        348.42 ms |  202.55x |
| `plain99`   | 534.03 µs |        307.22 ms |  575.29x |
| `plain999`  | 286.32 µs |        307.67 ms | 1074.58x |
| `plainonly` |  83.05 µs |        322.92 ms | 3888.06x |
| `when`      |   2.58 ms |        114.16 ms |   44.25x |

## Compatibility Flags

`CompatFlags` controls whether `rcbs` reproduces specific RisuAI `risuChatParser` quirks, and provides two presets:

- `CompatFlags::PANPKA` (default): all flags `false` — uses clean behavior bounded by `Budget`.
- `CompatFlags::COMPAT`: all flags `true` — mirrors `risuChatParser` behavior.

Because `CompatFlags` is `#[non_exhaustive]`, customize individual flags starting from a preset:

```rust
use rcbs::{CompatFlags, Options};

let mut compat = CompatFlags::PANPKA;
compat.eager_when = true;
let opt = Options { compat, ..Default::default() };
```

Setting each flag to `true` enables the corresponding `risuChatParser` quirk:

### `stack_limit`

Caps `#func` and nested prompt call depth at 20 (`ERROR: Call stack limit reached`). When `false`, bounded only by `Budget::depth`.

### `scope_limit`

Caps open tag/block nesting at 511 scopes; deeper tags never close and unwind to `<`. When `false`, no artificial scope cap is enforced.

### `eager_when`

Evaluates both `#when` arms eagerly before selecting the matching branch. When `false`, evaluates `#when` lazily and skips the untaken arm.

### `eager_call`

Expands `call::` even inside pure or skipped blocks (such as false `#if` or `#pure`). When `false`, skips `call::` in those blocks.

### `leak_funcs`

Keeps `#func` definitions declared inside a nested prompt render alive in the caller if any function was called. When `false`, discards nested definitions on return.

### `leak_proto`

Mirrors `Object.prototype` key leakage (`__proto__`, `constructor`, `toString`, etc.) in `tempvar`, `settempvar`, and `getglobalvar`. When `false`, performs clean map lookups without prototype leakage.

### `render_throw`

Throws (`Error::Throw`, restoring the outer tag in nested renders) when `element` or `getglobalvar` yields a non-string value. When `false`, formats non-string values as text.

### `drop_visualize`

Disables `Options::visualize` inside nested prompt renders. When `false`, propagates `Options::visualize` to nested renders.

### `div_timestamp`

Divides the custom timestamp argument in `{{time::...}}` and `{{date::...}}` by `1000`. When `false`, uses the timestamp in milliseconds as given.

## License

Licensed under [GPL-3.0-or-later](LICENSE.txt).
