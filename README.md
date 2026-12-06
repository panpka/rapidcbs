# RapidCBS

Extremely fast RisuAI CBS (Curly Braced Syntax) template engine written in Rust.

## Usage

Add the crate to your `Cargo.toml` (the library name is `rcbs`):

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

- **Compatibility modes**: `CompatFlags::COMPAT` mirrors RisuAI `risuChatParser` quirks (call stack and scope limits, eager `#when` / `call::`, leaked `#func` definitions, `Object.prototype` members leaking into `tempvar` / `getglobalvar` lookups, nested render throws, dropped `visualize`). The default `CompatFlags::PANPKA` uses cleaner semantics such as lazy `#when` and budget-bounded depth.
- **JavaScript-compatible semantics**: `JsStr` / `JsString` preserve UTF-16 code units (including unpaired surrogates) via CESU-8, with JS-compatible number formatting and JSON array/object operations.
- **Fast paths and bounded execution**: Plain inputs without tags borrow the input directly (`Cow::Borrowed`), leaf tags bypass buffer staging, and `Budget { depth, alloc }` bounds recursion and output growth.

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

## License

Licensed under [GPL-3.0-or-later](LICENSE.txt).
