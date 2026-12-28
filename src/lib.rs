//! Extremely fast RisuAI CBS (Curly Braced Syntax) template engine.
//!
//! Implement [`Context`] for your host and evaluate templates with [`render`].
//! Lookups are lazy: [`Context`] methods are called only when a template tag
//! needs that value.
//!
//! # Example
//!
//! ```
//! use rcbs::{
//!     BoolContext, Context, JsStr, ListContext, Options, TextContext, render,
//! };
//!
//! struct Host;
//!
//! impl Context for Host {
//!     fn get_text(&mut self, key: TextContext) -> Option<&JsStr> {
//!         match key {
//!             TextContext::UserName => Some(JsStr::from_str("Alice")),
//!             TextContext::CharName => Some(JsStr::from_str("Bob")),
//!             _ => None,
//!         }
//!     }
//!     // ... implement remaining `Context` methods
//! #   fn get_bool(&mut self, _: BoolContext) -> bool { false }
//! #   fn get_list_item(&mut self, _: ListContext, _: usize) -> Option<&JsStr> { None }
//! #   fn get_list_len(&mut self, _: ListContext) -> Option<usize> { None }
//! #   fn set_chat_var(&mut self, _: &JsStr, _: Option<&JsStr>) {}
//! #   fn get_chat_var(&mut self, _: &JsStr) -> Option<&JsStr> { None }
//! #   fn get_global_var(&mut self, _: &JsStr) -> Option<&JsStr> { None }
//! #   fn get_curr_index(&mut self) -> Option<usize> { None }
//! #   fn get_last_msg(&mut self, _: &JsStr, _: usize) -> Option<usize> { None }
//! #   fn get_msg_time(&mut self, _: usize) -> Option<Option<f64>> { None }
//! #   fn is_module_enabled(&mut self, _: Option<&JsStr>) -> bool { false }
//! #   fn get_module_asset(&mut self, _: Option<&JsStr>, _: usize) -> Option<&JsStr> { None }
//! #   fn get_module_asset_len(&mut self, _: Option<&JsStr>) -> Option<usize> { None }
//! #   fn to_locale_time(&mut self, _: f64) -> &JsStr { JsStr::from_str("") }
//! #   fn to_locale_date(&mut self, _: f64) -> &JsStr { JsStr::from_str("") }
//! #   fn utc_offset(&mut self, _: f64) -> f64 { 0.0 }
//! #   fn now(&mut self) -> f64 { 0.0 }
//! #   fn random(&mut self) -> f64 { 0.0 }
//! }
//!
//! let src = JsStr::from_str("Hello {{user}}, I'm {{char}}!");
//! let out = render(src, &Options::default(), &mut Host)?;
//! assert_eq!(out.to_string_lossy(), "Hello Alice, I'm Bob!");
//! # Ok::<(), rcbs::Error>(())
//! ```
//!
//! # Main items
//!
//! - [`render`]: Evaluates a CBS template into a borrowed or owned [`JsStr`].
//! - [`Context`], [`TextContext`], [`BoolContext`], [`ListContext`]: Lazy host
//!   callback interface.
//! - [`Options`], [`Budget`], [`CompatFlags`], [`VarWrites`]: Execution limits,
//!   `risuChatParser` compatibility flags, and variable write handling.
//! - [`JsStr`], [`JsString`], [`CodePoint`], [`CodePoints`], [`CodeUnits`],
//!   [`JsSplit`]: WTF-8 strings preserving JavaScript UTF-16 code units
//!   (including unpaired surrogates) and UTF-16 comparison order.
//! - [`Error`], [`Result`]: Budget limits and compatibility throw errors.

mod engine;
mod error;
mod input;
mod jsimpl;

pub use engine::render;
pub use error::{Error, Result};
pub use input::{
	BoolContext, Budget, CompatFlags, Context, ListContext, Options, TextContext,
	VarWrites,
};
pub use jsimpl::{CodePoint, CodePoints, CodeUnits, JsSplit, JsStr, JsString};
