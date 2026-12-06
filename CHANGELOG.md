# Changelog

## [0.2.0] - 2026-12-07

### Changed

- **Breaking:** Mark `CompatFlags` `#[non_exhaustive]` and add `CompatFlags::leak_proto` (`false` in `CompatFlags::PANPKA`, `true` in `CompatFlags::COMPAT`). Downstream code should construct custom flags by starting from `CompatFlags::PANPKA` or `CompatFlags::COMPAT` instead of a struct literal (#15).

### Fixed

- Mirror `risuChatParser`'s `Object.prototype` key leakage (`__proto__`, `constructor`, `toString`, etc.) in `tempvar`, `settempvar`, and `getglobalvar` when `CompatFlags::leak_proto` is enabled (#14, #15).

## [0.1.2] - 2026-12-07

### Fixed

- Eliminate quadratic (`O(n²)`) slowdown when unwinding deeply nested unclosed tags and blocks in `CompatFlags::COMPAT` mode by compacting the output buffer in linear time (#11, #12).

## [0.1.1] - 2026-12-06

### Added

- Re-export `JsSplit` (with `Clone`, `Debug`, and `FusedIterator`) from the crate root (#6).
- Add `JsStr` methods: `is_unit_boundary`, `floor_unit_boundary`, `strip_suffix`, `code_point_at`, `is_valid_utf16`, and `to_valid_utf16` (#6).
- Add `JsString::capacity` and expose `JsString::reserve` (#6).
- Implement `AsRef<[u8]>` for `JsStr` and `JsString`, and `From<String>`, `From<&JsStr>`, `From<Cow<'_, JsStr>>`, `PartialEq<str>`, `FromIterator` / `Extend` (`u16`, `char`, `&JsStr`), and `std::fmt::Write` for `JsString` (#6).

### Changed

- `JsString::truncate` is now a no-op when `len >= self.len()`, matching `String::truncate` (#3).
- Accelerate `JsStr::len_units`, `JsStr::char_at`, `JsStr::char_code_at`, and `JsStr::code_point_at` with 8-byte SWAR scanning and an ASCII fast path (#6).
- Optimize internal `JsStr` slicing (`split_once`, `rsplit_once`, `trim` family) and `JsSplit::next` inlining, eliminating hot-path boundary-check overhead and speeding up plain-text rendering (#9).

### Fixed

- **Soundness:** Enforce UTF-16 code-unit boundary and bounds checks in release builds for `JsStr` `Index` slicing, `JsString::truncate`, `JsString::replace_range`, and `JsString::split_off`, preventing undefined behavior in `JsStr::as_str` and `JsString::into_string_lossy` (#2, #3).
- Reject supplementary characters (`U+10000` and above) in `AsRef<JsStr>` for `str` and `String` in release builds as well as debug builds (#3).
- Fix infinite loop / OOM in release builds when calling `JsStr::split("")`; an empty delimiter now splits into single UTF-16 code units (yielding nothing for `""`), matching JavaScript `String.prototype.split("")` (#4, #5).
- Handle JavaScript `TypeError` when converting JSON objects with an own `"toString"` property (or arrays containing them) in string/number conversions and array builtins (#7).
- Treat `"__proto__"` assignment on JSON booleans, numbers, and strings as a no-op, matching JavaScript strict-mode semantics (#7).
- Preserve `-0` in `Math.round` for values in `[-0.5, 0)` (#8).
- Return `0` repetitions immediately when repeating an empty string with a large finite count instead of saturating the count cast (#8).

## [0.1.0] - 2026-12-05

Initial release.

### Added

- Core CBS template renderer (`rcbs::render`) with zero-copy plain-text fast path and leaf-tag evaluation.
- Block and macro support: `#if`, `#if_pure`, `#when` (eager and lazy with `:else`), `#each`, `#func` / `call::`, `#pure`, `#pure_display`, `#code`, `#escape`, legacy `{#if ... #}`, and Tavern `<user>` / `<char>` / `<bot>` macros.
- Built-in functions for variables, chat history/metadata, nested prompt rendering, arrays and dictionaries, math/logic/comparison operators (`calc`, `? `), and text/encoding/escape utilities.
- JavaScript-compatible string (`JsStr`, `JsString`), number, and JSON semantics.
- Configurable execution limits (`Budget`) and RisuAI compatibility flags (`CompatFlags::PANPKA` and `CompatFlags::COMPAT`).
