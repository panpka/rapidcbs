# RapidCBS

English | [한국어](README.ko.md)

Extremely fast RisuAI CBS (Curly Braced Syntax) template engine written in Rust.

## Used by

| Project                                                       | Since        | Package                             | Status                      |
| ------------------------------------------------------------- | ------------ | ----------------------------------- | --------------------------- |
| [PocketRisu](https://github.com/PocketRisu/PocketRisu)        | v1.20.1      | [Risu SDK](pkgs/risu-sdk/README.md) | Default CBS parser          |
| [PocketRisu-Kei](https://github.com/seto-sama/PocketRisu-Kei) | v2.6.0       | [Risu SDK](pkgs/risu-sdk/README.md) | Default CBS parser          |
| [RisuAI](https://github.com/kwaroran/Risuai)                  | v2026.12.240 | [Risu SDK](pkgs/risu-sdk/README.md) | Default CBS parser          |
| [RisuBard](https://github.com/rpaddict/RisuBard)              | v1.1.7       | [Risu SDK](pkgs/risu-sdk/README.md) | Default CBS parser          |
| [RisuPost](https://github.com/skylight0331/RisuPost)          | v1.4.2       | [Risu SDK](pkgs/risu-sdk/README.md) | Opt-in experimental feature |
| [RisuTanium](https://github.com/yor42/RisuTanium)             | v0.1.4       | [Risu SDK](pkgs/risu-sdk/README.md) | Default CBS parser          |
| [Uimori](https://github.com/woduseh/Uimori)                   | v1.0.0       | [Risu SDK](pkgs/risu-sdk/README.md) | Default CBS parser          |

## Usage

Add the crate to your `Cargo.toml`:

```sh
cargo add pka-rapidcbs
```

Implement `rcbs::Context` for your host and render a template with `rcbs::render`:

```rust
use rcbs::{Context, JsStr, Options, TextContext, render};

struct MyHost;

impl Context for MyHost {
	fn get_text(&mut self, key: TextContext) -> Option<&JsStr> {
		match key {
			TextContext::UserName => Some(JsStr::from_str("Alice")),
			TextContext::CharName => Some(JsStr::from_str("Bob")),
			_ => None,
		}
	}
	// ... implement remaining `Context` methods
}

fn main() -> rcbs::Result<()> {
	let src = JsStr::from_str("Hello {{user}}, I'm {{char}}!");
	let out = render(src, &Options::default(), &mut MyHost)?;
	assert_eq!(out.to_string_lossy(), "Hello Alice, I'm Bob!");
	Ok(())
}
```

`Context` methods are called on every tag that needs a host value, so keep lookups cheap. For example, switching the benchmark host from `FxHashMap` to the standard SipHash `HashMap` slowed `plain95` from 1.51 ms to 1.91 ms.

## Features

- **Compatibility modes**: Switch between clean default mode (`CompatFlags::PANPKA`) and bug-for-bug `risuChatParser` compatibility (`CompatFlags::COMPAT`), or combine individual flags (see [Compatibility Flags](#compatibility-flags)).
- **JS-compatible behavior**: `JsStr` / `JsString` preserve UTF-16 code units (including unpaired surrogates) via WTF-8, with JS-compatible number formatting and JSON array/object operations.
- **Execution limits**: `Budget { depth, alloc }` bounds recursion depth and output growth.

## Benchmarks

Measured with `cargo xtask bench` against the original `risuChatParser` (Node.js v26.15.0) using `CompatFlags::COMPAT` on an AMD Ryzen 5 9600X (Linux x86_64, `rustc 1.100.0`, `--release`) with the `performance` power profile (`powerprofilesctl set performance`). The host is the in-memory `Context` in `xtask/src/host.rs`. Each corpus in `xtask/corpus/` is scaled to ~2M tokens; each run takes the median of 10 batched samples after warm-up, and the values are the median of 5 runs:

| Template    |    `rcbs` | `risuChatParser` |  Speedup |
| ----------- | --------: | ---------------: | -------: |
| `json`      |  10.01 ms |        235.06 ms |   23.48x |
| `plain95`   |   1.51 ms |        239.17 ms |  158.39x |
| `plain99`   | 445.97 µs |        240.72 ms |  539.77x |
| `plain999`  | 219.99 µs |        229.96 ms | 1045.32x |
| `plainonly` |  60.84 µs |        235.34 ms | 3868.18x |
| `when`      |   2.11 ms |         85.36 ms |   40.45x |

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

```
{{#func f}}{{#if {{equal::{{arg::1}}::0}}}}{{return::done}}{{/if}}{{call::f::{{calc::{{arg::1}}-1}}}}{{/func}}{{call::f::20}}
```

- `false`: `"done"`
- `true`: `"ERROR: Call stack limit reached"`

### `scope_limit`

Caps open tag/block nesting at 511 scopes; deeper tags never close and unwind to `<`. When `false`, no artificial scope cap is enforced.

With `TextContext::UserName = "Alice"` and 510 unclosed `{{` before `{{user}}`:

- `false`: ends with `"{{Alice"` (`{{user}}` closes and evaluates normally)
- `true`: ends with `"{{<user}}"` (the 511th tag never closes and unwinds `{{` to `<`)

### `eager_when`

Evaluates both `#when` arms eagerly before selecting the matching branch. When `false`, evaluates `#when` lazily and skips the untaken arm.

```
{{#when::1}}{{settempvar::x::a}}{{:else}}{{settempvar::x::b}}{{/when}}{{tempvar::x}}
```

- `false`: `"a"` (`:else` is skipped)
- `true`: `"b"` (both arms run, so `settempvar::x::b` overwrites `x`)

### `eager_call`

Expands `call::` even inside pure or skipped blocks (such as false `#if` or `#pure`). When `false`, skips `call::` in those blocks.

```
{{#func f}}hi{{/func}}{{#pure}}{{call::f}}{{/pure}}
```

- `false`: `"{{call::f}}"`
- `true`: `"hi"`

### `leak_funcs`

Keeps `#func` definitions declared inside a nested prompt render alive for subsequent nested prompt renders in the caller if any function was called. When `false`, discards nested definitions on return.

With `TextContext::Persona = "{{#func f}}hi{{/func}}{{call::f}}"` and `TextContext::Description = "{{call::f}}"`:

```
{{persona}} / {{description}}
```

- `false`: `"hi / {{call::f}}"`
- `true`: `"hi / hi"`

### `leak_proto`

Mirrors `Object.prototype` key leakage (`__proto__`, `constructor`, `toString`, etc.) in `tempvar`, `settempvar`, and `getglobalvar`. When `false`, performs clean map lookups without prototype leakage.

```
{{tempvar::toString}}
```

- `false`: `""`
- `true`: `"function toString() { [native code] }"`

```
{{settempvar::__proto__::x}}{{tempvar::__proto__}}
```

- `false`: `"x"`
- `true`: `"[object Object]"` (`__proto__` assignment is dropped)

### `render_throw`

Throws (`Error::Throw`, restoring the outer tag in nested renders) when `element` or `getglobalvar` yields a non-string value. When `false`, formats non-string values as text.

```
{{element::[1, 2]::0}}
```

- `false`: `"1"`
- `true`: `Err(Error::Throw)`

In a nested render with `TextContext::Persona = "{{element::[1, 2]::0}}"`:

```
{{persona}}
```

- `false`: `"1"`
- `true`: `"{{persona}}"` (outer tag is restored)

### `drop_visualize`

Disables `Options::visualize` inside nested prompt renders. When `false`, propagates `Options::visualize` to nested renders.

With `Options { visualize: true, .. }` and `TextContext::Persona = "{{comment::hi}}"`:

```
{{persona}}
```

- `false`: `"<div class=\"risu-comment\">hi</div>"`
- `true`: `""`

### `div_timestamp`

Divides the custom timestamp argument in `{{time::...}}` and `{{date::...}}` by `1000`. When `false`, uses the timestamp in milliseconds as given.

With `utc_offset = 0.0` (UTC):

```
{{date::YYYY-MM-DD::1700000000000}}
```

- `false`: `"2023-11-14"`
- `true`: `"1970-01-20"` (`1700000000000 / 1000` ms)

## License

Licensed under [GPL-3.0-or-later](LICENSE.txt).
