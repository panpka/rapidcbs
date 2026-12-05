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

- **Compatibility modes**: `CompatFlags::COMPAT` mirrors RisuAI `risuChatParser` quirks (call stack and scope limits, eager `#when` / `call::`, leaked `#func` definitions, nested render throws, dropped `visualize`). The default `CompatFlags::PANPKA` uses cleaner semantics such as lazy `#when` and budget-bounded depth.
- **JavaScript-compatible semantics**: `JsStr` / `JsString` preserve UTF-16 code units (including unpaired surrogates) via CESU-8, with JS-compatible number formatting and JSON array/object operations.
- **Fast paths and bounded execution**: Plain inputs without tags borrow the input directly (`Cow::Borrowed`), leaf tags bypass buffer staging, and `Budget { depth, alloc }` bounds recursion and output growth.

## License

Licensed under [GPL-3.0-or-later](LICENSE.txt).
