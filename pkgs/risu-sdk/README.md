# @panpka/rapidcbs

English | [한국어](README.ko.md)

WebAssembly + TypeScript SDK for [RapidCBS](https://github.com/panpka/rapidcbs), an extremely fast RisuAI CBS (Curly Braced Syntax) template engine.

Drop-in replacement for RisuAI's `risuChatParser`. Ships the JS wrapper and `rcbs.wasm` (`@panpka/rapidcbs/rcbs.wasm`).

## Usage

Install the package:

```sh
npm install @panpka/rapidcbs
```

Load `@panpka/rapidcbs/rcbs.wasm` once with `initPanpkaRcbs` (pass a fetch URL, `URL`, bytes, or a compiled `WebAssembly.Module`), and render templates with `rcbsChatParser`:

```ts
import {
	initPanpkaRcbs,
	type RCBSArgs,
	type RCBSHost,
	rcbsChatParser,
} from "@panpka/rapidcbs";

const host: RCBSHost<RCBSArgs> = {
	getText(key, _args) {
		if (key === "userName") return "Alice";
		if (key === "charName") return "Bob";
		return undefined;
	},
	// ... implement remaining `RCBSHost` methods
};

await initPanpkaRcbs("/path/to/rcbs.wasm", host);

const out = rcbsChatParser("Hello {{user}}, I'm {{char}}!");
// "Hello Alice, I'm Bob!"
```

To replace the module or host, call `dropPanpkaRcbs()` and then `initPanpkaRcbs` again. Full API details and edge cases are documented in the TypeScript declarations (`src/index.ts`).

### Host caching

Chat variables are cached inside WASM and this cache cannot be turned off. `getChatVar` usually calls the host once per key, and `setChatVar` writes are delayed and merged (they may flush during a render, not only at the end).

Because of this, your host must follow these rules:

- `getChatVar` must return the last string written by `setChatVar`.
- Other callbacks must not change chat variables during a render.
- Do not rely on side effects that depend on how many times `setChatVar` is called.

## Options

All fields in `RCBSArgs` are optional. The `args` object is forwarded as-is to every host callback.

- `runVar`: Run variable write tags and remove them from output. `rmVar` takes priority.
- `rmVar`: Remove variable write tags without running them. Takes priority over `runVar`.
- `tokenizeAccurate`: Evaluate non-deterministic built-ins (time, random) deterministically.
- `visualize`: Render for UI display (`comment`, `file`).
- `compat`: `"panpka"` (default) or `"compat"` to reproduce original CBS quirks. See [Compatibility Flags](https://github.com/panpka/rapidcbs#compatibility-flags) in the root README.
- `budget`: `{ depth?, alloc? }` limits for nesting depth and allocation (bytes).

## Building

From the repository root:

```sh
cargo risu-sdk
npm --prefix pkgs/risu-sdk run build
npm --prefix pkgs/risu-sdk run check
```

Set `RCBS_WASM` to point `build` at a different wasm file.

## License

Licensed under [GPL-3.0-or-later](https://github.com/panpka/rapidcbs/blob/main/LICENSE.txt).
