# Changelog

## [Unreleased]

## [0.1.0] - 2026-12-05

Initial release.

### Added

- Core CBS template renderer (`rcbs::render`) with zero-copy plain-text fast path and leaf-tag evaluation.
- Block and macro support: `#if`, `#if_pure`, `#when` (eager and lazy with `:else`), `#each`, `#func` / `call::`, `#pure`, `#pure_display`, `#code`, `#escape`, legacy `{#if ... #}`, and Tavern `<user>` / `<char>` / `<bot>` macros.
- Built-in functions for variables, chat history/metadata, nested prompt rendering, arrays and dictionaries, math/logic/comparison operators (`calc`, `? `), and text/encoding/escape utilities.
- JavaScript-compatible string (`JsStr`, `JsString`), number, and JSON semantics.
- Configurable execution limits (`Budget`) and RisuAI compatibility flags (`CompatFlags::PANPKA` and `CompatFlags::COMPAT`).
